//! Экран настроек клавиатуры.

use crate::{Hub, Look, Write, glass, keyboard, modes_view::Field, rebase, row, scrolling, title};
use gpui::{
    AnyElement, Context, Div, Entity, FontWeight, Hsla, Rgba, Role, SharedString, Subscription,
    Toggled, Window, div, hsla, linear_color_stop, linear_gradient, prelude::*, px, relative, rgba,
};
use gpui_component::{
    input::{Input, InputEvent, InputState},
    slider::{Slider, SliderEvent, SliderState, ValueMapping},
};
use keyboard::{Board, EFFECT_BY_KEY, EFFECTS, Layer, Light, Memory, Mode, Modes, Rgb, Travel};
use std::path::Path;

const WASD: [u8; 4] = [34, 49, 50, 51];
/// Сотые доли миллиметра.
const PRESETS: [(&str, u16); 3] = [
    ("Быстро 0,4", 40),
    ("Обычно 1,2", 120),
    ("Для набора 2,0", 200),
];
/// Чувствительность rapid trigger сразу после включения.
const RAPID_DEFAULT: u16 = 10;

#[derive(Clone, Copy, PartialEq)]
pub enum Section {
    Keys,
    Travel,
    Modes,
    Light,
    Macros,
    Settings,
}

const SECTIONS: [(Section, &str); 6] = [
    (Section::Keys, "Назначения"),
    (Section::Travel, "Срабатывание"),
    (Section::Modes, "Режимы"),
    (Section::Light, "Подсветка"),
    (Section::Macros, "Макросы"),
    (Section::Settings, "Параметры"),
];
const COLORS: [(&str, Rgb); 9] = [
    ("Красный", [255, 0, 0]),
    ("Оранжевый", [255, 80, 0]),
    ("Жёлтый", [255, 255, 0]),
    ("Зелёный", [0, 255, 0]),
    ("Голубой", [0, 255, 255]),
    ("Синий", [0, 0, 255]),
    ("Фиолетовый", [128, 0, 255]),
    ("Розовый", [255, 0, 128]),
    ("Белый", [255, 255, 255]),
];
/// Разделы, которым у этой модели есть что показать.
fn sections(board: &Board) -> impl Iterator<Item = (Section, &'static str)> + use<> {
    let (magnetic, modes) = (board.magnetic, board.modes);
    SECTIONS.into_iter().filter(move |s| match s.0 {
        Section::Travel => magnetic,
        Section::Modes => modes > Modes::Nothing,
        _ => true,
    })
}

const LAYERS: [(Layer, &str); 2] = [(Layer::Base, "Обычный слой"), (Layer::Fn, "С зажатой Fn")];

pub struct KeyboardEditor {
    /// Память на момент чтения и она же с правками.
    base: Memory,
    pub draft: Memory,
    section: Section,
    /// В порядке выделения: в паре важно, какая клавиша первая.
    pub selected: Vec<u8>,
    /// Клавиша с режимом и её поле, которое ждёт выбора на схеме.
    pub picking: Option<(u8, Field)>,
    /// Слой, в который попадают назначения.
    layer: Layer,
    /// Открытый макрос, может быть ещё пустым.
    pub macro_id: u8,
    search: Entity<InputState>,
    actuation: Entity<SliderState>,
    press: Entity<SliderState>,
    release: Entity<SliderState>,
    hue: Entity<SliderState>,
    _events: Vec<Subscription>,
}

impl KeyboardEditor {
    pub fn new(memory: &Memory, window: &mut Window, cx: &mut Context<Hub>) -> Self {
        let deepest = f32::from(memory.board.travel_max);
        let actuation = cx.new(|_| SliderState::new().min(10.).max(deepest).step(5.));
        let rapid = move |_: &mut Context<SliderState>| {
            SliderState::new()
                .min(1.)
                .max(deepest)
                .step(1.)
                .mapping(ValueMapping::Logarithmic)
        };
        let (press, release) = (cx.new(rapid), cx.new(rapid));
        let search =
            cx.new(|cx| InputState::new(window, cx).placeholder("Найти: громче, F5, Home"));
        type Set = fn(&mut Travel, u16);
        let set: [(_, Set); 3] = [
            (&actuation, |t, v| t.actuation = v),
            (&press, |t, v| t.press = v),
            (&release, |t, v| t.release = v),
        ];
        let mut events: Vec<_> = set
            .into_iter()
            .map(|(slider, set)| {
                cx.subscribe(slider, move |hub: &mut Hub, _, event: &SliderEvent, cx| {
                    if let SliderEvent::Change(v) = event {
                        let value = v.end().round() as u16;
                        hub.edit_keyboard(cx, |e| e.edit_travel(|t| set(t, value)));
                    }
                })
            })
            .collect();
        let hue = cx.new(|_| SliderState::new().min(0.).max(359.).step(1.));
        events.push(
            cx.subscribe(&hue, |hub: &mut Hub, _, event: &SliderEvent, cx| {
                if let SliderEvent::Change(v) = event {
                    hub.paint(cx, Some(from_hue(v.end())));
                }
            }),
        );
        events.push(cx.subscribe(&search, |_, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                cx.notify();
            }
        }));
        let mut editor = Self {
            base: memory.clone(),
            draft: memory.clone(),
            section: if memory.board.magnetic {
                Section::Travel
            } else {
                Section::Keys
            },
            selected: Vec::new(),
            picking: None,
            layer: Layer::Base,
            macro_id: 0,
            search,
            actuation,
            press,
            release,
            hue,
            _events: events,
        };
        editor.show_selected(window, cx);
        editor
    }

    pub fn dirty(&self) -> bool {
        self.draft != self.base
    }

    /// Показывает профиль как незаписанные правки.
    pub fn load(
        &mut self,
        bytes: &[u8],
        window: &mut Window,
        cx: &mut Context<Hub>,
    ) -> Result<(), String> {
        let memory = self.base.with_backup(bytes);
        self.draft = memory.ok_or("Профиль клавиатуры повреждён")?;
        self.show_selected(window, cx);
        Ok(())
    }

    pub fn refresh(
        &mut self,
        fresh: &Memory,
        keep: bool,
        window: &mut Window,
        cx: &mut Context<Hub>,
    ) {
        if keep {
            self.draft.keep_edits(&self.base, fresh);
        }
        Memory::follow_light(&mut self.base, &mut self.draft, fresh);
        rebase(&mut self.base, &mut self.draft, fresh, keep);
        self.show_selected(window, cx);
    }

    pub fn undo(&mut self, window: &mut Window, cx: &mut Context<Hub>) {
        self.draft = self.base.clone();
        self.show_selected(window, cx);
    }

    /// Ставит ползунки по первой выделенной клавише.
    fn show_selected(&mut self, window: &mut Window, cx: &mut Context<Hub>) {
        if let Some(color) = self.color() {
            let hue = Hsla::from(gpui_color(color)).h * 360.;
            self.hue.update(cx, |s, cx| s.set_value(hue, window, cx));
        }
        let Some(&slot) = self.selected.first() else {
            return;
        };
        let travel = self.draft.travel(slot);
        // 0 значит «не задано», такого места на ползунке нет
        for (slider, value, unset) in [
            (&self.actuation, travel.actuation, PRESETS[1].1),
            (&self.press, travel.press, RAPID_DEFAULT),
            (&self.release, travel.release, RAPID_DEFAULT),
        ] {
            let shown = if value > 0 { value } else { unset };
            slider.update(cx, |s, cx| s.set_value(f32::from(shown), window, cx));
        }
    }

    /// Меняет ход выделенных клавиш, не трогая остальные их значения.
    fn edit_travel(&mut self, edit: impl Fn(&mut Travel)) -> Result<(), String> {
        for &slot in &self.selected {
            // У ручек хода нет
            if self.draft.board.usage(slot).is_none() && self.draft.board.label(slot) != "Fn" {
                continue;
            }
            let mut travel = self.draft.travel(slot);
            if travel.actuation == 0 {
                travel.actuation = PRESETS[1].1;
            }
            edit(&mut travel);
            self.draft.set_travel(slot, travel)?;
        }
        Ok(())
    }

    /// Цвет эффекта или первой выделенной клавиши, смотря что сейчас настраивается.
    fn color(&self) -> Option<Rgb> {
        let light = self.draft.light();
        if light.effect == EFFECT_BY_KEY {
            self.selected.first().map(|&slot| self.draft.lit(slot))
        } else {
            light.color
        }
    }

    /// Схема клавиш нужна не всем разделам.
    fn shows_keys(&self) -> bool {
        match self.section {
            Section::Macros | Section::Settings => false,
            Section::Light => self.draft.light().effect == EFFECT_BY_KEY,
            _ => true,
        }
    }

    /// Точка срабатывания большинства клавиш, 0: у большинства своей нет.
    fn usual_actuation(&self) -> u16 {
        let keys = self.draft.board.keys().filter(|k| k.usage > 0);
        let all: Vec<u16> = keys.map(|k| self.draft.travel(k.slot).actuation).collect();
        let count = |v: u16| all.iter().filter(|&&x| x == v).count();
        all.iter().copied().max_by_key(|&v| count(v)).unwrap_or(0)
    }

    /// Выделенные клавиши, у которых на текущем слое не заводское назначение.
    fn selected_remaps(&self) -> Vec<u8> {
        let remaps = self.draft.remaps();
        let changed = |slot: &u8| remaps.contains(&(self.layer, *slot));
        self.selected.iter().copied().filter(changed).collect()
    }

    /// Подпись под буквой и доля заливки для каждой клавиши.
    fn captions(&self) -> impl Fn(u8) -> (String, f32) + '_ {
        let usual = self.usual_actuation();
        let remaps = self.draft.remaps();
        let pairs = self.draft.pairs();
        let modes = self.draft.modes();
        move |slot| match self.section {
            Section::Keys => {
                let changed = remaps.contains(&(self.layer, slot));
                let name = self.draft.function(self.layer, slot);
                // На слое Fn подписаны только клавиши, которые с ней делают что-то другое
                let special = self.layer == Layer::Fn
                    && name != "ничего не задано"
                    && name != self.draft.function(Layer::Base, slot);
                let short = name
                    .trim_start_matches("Подсветка ")
                    .trim_end_matches(" подсветки")
                    .trim_end_matches(" настроек")
                    .trim_end_matches(" функция");
                let caption = if changed || special {
                    short.into()
                } else {
                    String::new()
                };
                (caption, f32::from(changed))
            }
            Section::Travel => {
                let travel = self.draft.travel(slot);
                let rapid = if travel.press > 0 { " RT" } else { "" };
                match travel.actuation {
                    0 => (String::new(), 0.),
                    v if v == usual => (millimetres(v) + rapid, 0.),
                    v => {
                        let deepest = f32::from(self.draft.board.travel_max);
                        (millimetres(v) + rapid, f32::from(v) / deepest)
                    }
                }
            }
            Section::Modes if pairs.iter().any(|p| [p.first, p.second].contains(&slot)) => {
                ("пара".into(), 1.)
            }
            Section::Light => (String::new(), f32::from(self.draft.lit(slot) != [0; 3])),
            Section::Modes => match modes.iter().find(|m| m.0 == slot).map(|m| m.1) {
                Some(Mode::HoldTap { .. }) => ("касание".into(), 1.),
                Some(Mode::Toggle(_)) => ("перекл.".into(), 1.),
                Some(Mode::Depth(_)) => ("глубина".into(), 1.),
                None => (String::new(), 0.),
            },
            Section::Macros | Section::Settings => (String::new(), 0.),
        }
    }

    fn selection_text(&self) -> String {
        if let Some((slot, _)) = self.picking {
            return format!(
                "Нажми на схеме клавишу для {}",
                self.draft.board.label(slot)
            );
        }
        const SHOWN: usize = 8;
        let names: Vec<_> = self
            .selected
            .iter()
            .take(SHOWN)
            .map(|&slot| self.draft.board.label(slot))
            .collect();
        match self.selected.len() {
            0 => "Выбери клавиши на схеме".into(),
            n if n > SHOWN => format!("Выбрано: {} и ещё {}", names.join(", "), n - SHOWN),
            _ => format!("Выбрано: {}", names.join(", ")),
        }
    }
}

fn gpui_color([r, g, b]: Rgb) -> Rgba {
    rgba(u32::from_be_bytes([r, g, b, 0xFF]))
}

fn from_hue(degrees: f32) -> Rgb {
    let c = Rgba::from(hsla(degrees / 360., 1., 0.5, 1.));
    [c.r, c.g, c.b].map(|v| (v * 255.).round() as u8)
}

/// Шестая часть радуги, начиная с оттенка `from`.
fn rainbow(from: f32) -> Div {
    let stop = |hue, at| linear_color_stop(gpui_color(from_hue(hue)), at);
    div()
        .flex_1()
        .bg(linear_gradient(90., stop(from, 0.), stop(from + 60., 1.)))
}

/// Чёрный текст на светлой заливке, белый на тёмной.
fn text_on([r, g, b]: Rgb) -> u32 {
    let light = 299 * u32::from(r) + 587 * u32::from(g) + 114 * u32::from(b);
    if light > 128_000 {
        0x000000ff
    } else {
        glass::WHITE
    }
}

fn millimetres(hundredths: u16) -> String {
    format!("{},{:02}", hundredths / 100, hundredths % 100)
}

/// Раздел, в котором показано назначение.
fn group(name: &str, action: [u8; 4]) -> &'static str {
    match action {
        [3, ..] => "Медиа",
        [6, ..] => "Макросы",
        [_, _, 0x3A..=0x45, _] => "F1–F12",
        [_, _, 0x46..=0x52, _] => "Навигация",
        [_, _, 0x53..=0x63, _] => "Цифровой блок",
        _ if name.chars().count() == 1 => "Буквы, цифры и знаки",
        _ => "Клавиши",
    }
}

impl Hub {
    pub fn edit_keyboard(
        &mut self,
        cx: &mut Context<Self>,
        edit: impl FnOnce(&mut KeyboardEditor) -> Result<(), String>,
    ) {
        if let Some(editor) = &mut self.keyboard {
            self.message = edit(editor).err().map(Err);
            cx.notify();
        }
    }

    fn edit_light(&mut self, cx: &mut Context<Self>, edit: impl FnOnce(&mut Light)) {
        self.edit_keyboard(cx, |e| {
            let mut light = e.draft.light();
            edit(&mut light);
            e.draft.set_light(light);
            Ok(())
        });
    }

    /// Красит выделенные клавиши или эффект. `None`: разноцветный эффект, а клавиши гаснут.
    fn paint(&mut self, cx: &mut Context<Self>, color: Option<Rgb>) {
        self.edit_keyboard(cx, |e| {
            let mut light = e.draft.light();
            if light.effect == EFFECT_BY_KEY {
                let color = color.unwrap_or_default();
                e.selected.iter().for_each(|&s| e.draft.set_lit(s, color));
            } else {
                light.color = color;
                e.draft.set_light(light);
            }
            Ok(())
        });
    }

    fn select(&mut self, slots: Vec<u8>, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(editor) = &mut self.keyboard {
            editor.selected = slots;
            editor.picking = None;
            editor.show_selected(window, cx);
            self.message = None;
            cx.notify();
        }
    }

    pub fn sections(&self, editor: &KeyboardEditor, cx: &mut Context<Self>) -> Div {
        let board = editor.draft.board;
        self.tabs(
            sections(board).map(|(section, label)| (label, section == editor.section)),
            move |hub, i, cx| {
                hub.edit_keyboard(cx, |e| {
                    if let Some((section, _)) = sections(board).nth(i) {
                        e.section = section;
                    }
                    e.picking = None;
                    Ok(())
                })
            },
            cx,
        )
    }

    pub fn keyboard_page(&self, editor: &KeyboardEditor, cx: &mut Context<Self>) -> Div {
        let page = div().size_full().flex().flex_col().gap(px(14.));
        let panel: AnyElement = match editor.section {
            Section::Keys => scrolling(self.keys_panel(editor, cx)).into_any_element(),
            Section::Travel => scrolling(self.travel_panel(editor, cx)).into_any_element(),
            Section::Modes => scrolling(self.modes_panel(editor, cx)).into_any_element(),
            Section::Light => scrolling(self.light_panel(editor, cx)).into_any_element(),
            Section::Macros => scrolling(self.keyboard_macros(cx)).into_any_element(),
            Section::Settings => scrolling(self.settings_panel(editor, cx)).into_any_element(),
        };
        page.when(editor.shows_keys(), |d| {
            d.child(self.key_map(editor, cx))
                .child(self.selection(editor, cx))
        })
        .child(
            self.glass
                .panel(28.)
                .min_h_0()
                .flex()
                .flex_col()
                .child(panel),
        )
    }

    fn key_map(&self, editor: &KeyboardEditor, cx: &mut Context<Self>) -> Div {
        let p = self.glass.palette;
        let captions = editor.captions();
        let board = editor.draft.board;
        let rows = board.rows();
        let row_width =
            |keys: &Vec<&keyboard::Key>| keys.iter().map(|k| k.gap + k.width).sum::<u8>();
        let widest = f32::from(rows.iter().map(row_width).max().unwrap_or(1));
        // Шесть рядов и ручки иначе не оставят места настройкам
        let height = if rows.len() > 5 { 42. } else { 52. };
        let rows = rows.into_iter().map(|keys| {
            let caps = keys.into_iter().map(|key| {
                let slot = key.slot;
                let (caption, fill) = captions(slot);
                let selected = editor.selected.contains(&slot);
                let lit =
                    (editor.section == Section::Light && fill > 0.).then(|| editor.draft.lit(slot));
                let cap = div()
                    .id(("key", usize::from(slot)))
                    .role(Role::Button)
                    .aria_label(format!("{} {caption}", key.label))
                    .aria_toggled(Toggled::from(selected))
                    .relative()
                    .h(px(height))
                    .rounded(px(11.))
                    .overflow_hidden()
                    .bg(rgba(p.cap))
                    .flex()
                    .flex_col()
                    .items_center()
                    .pt(px(if height < 50. { 2. } else { 7. }))
                    .text_size(px(14.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .when(fill > 0., |d| {
                        d.child(
                            div()
                                .absolute()
                                .top_0()
                                .left_0()
                                .w_full()
                                .h(relative(fill))
                                .rounded_t(px(11.))
                                .when(fill == 1., |d| d.rounded_b(px(11.)))
                                .bg(lit.map_or(rgba(p.depth), gpui_color)),
                        )
                    })
                    .when_some(lit, |d, color| d.text_color(rgba(text_on(color))))
                    .child(div().relative().child(key.label))
                    .child(
                        div()
                            .relative()
                            .max_w_full()
                            .px(px(3.))
                            .truncate()
                            .text_size(px(11.5))
                            .font_weight(FontWeight::MEDIUM)
                            .when(fill == 0., |d| d.text_color(rgba(p.muted)))
                            .child(SharedString::from(caption)),
                    )
                    .child(
                        // Рамка, а не тень: тень видна сквозь полупрозрачную клавишу
                        div()
                            .absolute()
                            .inset_0()
                            .rounded(px(11.))
                            .border_2()
                            .border_color(rgba(if selected { p.ink } else { 0 })),
                    )
                    .when(!self.busy, |d| {
                        d.focusable()
                            .tab_index(0)
                            .focus_visible(|s| s.bg(rgba(p.thumb)))
                            .hover(|s| s.bg(rgba(p.cap_hover)))
                            .cursor_pointer()
                            .on_click(cx.listener(move |hub, _, window, cx| {
                                if let Some(editor) = &hub.keyboard {
                                    if editor.picking.is_some() {
                                        match board.usage(slot) {
                                            Some(usage) => hub.pick_key(usage, cx),
                                            None => {
                                                hub.fail("Эта клавиша сюда не подходит".into(), cx)
                                            }
                                        }
                                        return;
                                    }
                                    let mut slots = editor.selected.clone();
                                    match slots.iter().position(|&s| s == slot) {
                                        Some(i) => drop(slots.remove(i)),
                                        None => slots.push(slot),
                                    }
                                    hub.select(slots, window, cx);
                                }
                            }))
                    });
                let units = f32::from(key.gap + key.width);
                div()
                    .w(relative(units / widest))
                    .flex()
                    .child(div().w(relative(f32::from(key.gap) / units)))
                    .child(div().flex_1().min_w_0().px(px(2.5)).child(cap))
            });
            div().flex().children(caps)
        });
        self.glass
            .panel(26.)
            .flex_none()
            .p(px(14.))
            .flex()
            .flex_col()
            .gap(px(5.))
            .children(rows)
    }

    fn selection(&self, editor: &KeyboardEditor, cx: &mut Context<Self>) -> Div {
        let any = !editor.selected.is_empty();
        let board = editor.draft.board;
        let all = move || {
            board
                .keys()
                .filter(|k| k.usage > 0)
                .map(|k| k.slot)
                .collect()
        };
        div()
            .flex_none()
            .flex()
            .items_center()
            .gap(px(8.))
            .child(self.pill("wasd", "WASD", true, cx, || WASD.to_vec()))
            .child(self.pill("all", "Все", true, cx, all))
            .child(self.pill("none", "Снять выбор", any, cx, Vec::new))
            .child(
                self.glass
                    .panel(20.)
                    .min_w_0()
                    .h(px(40.))
                    .px(px(18.))
                    .flex()
                    .items_center()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .child(SharedString::from(editor.selection_text())),
                    ),
            )
    }

    /// Стеклянная кнопка, которая выделяет клавиши.
    fn pill(
        &self,
        id: &'static str,
        label: &'static str,
        enabled: bool,
        cx: &mut Context<Self>,
        slots: impl Fn() -> Vec<u8> + 'static,
    ) -> Div {
        self.glass.panel(20.).flex_none().child(self.button(
            id,
            label,
            Look::Choice(false),
            enabled && !self.busy,
            cx,
            move |hub, window, cx| hub.select(slots(), window, cx),
        ))
    }

    fn travel_panel(&self, editor: &KeyboardEditor, cx: &mut Context<Self>) -> Div {
        let p = self.glass.palette;
        let Some(&first) = editor.selected.first() else {
            return div().child(title("Выбери клавиши, чтобы настроить их ход")).child(
                div().pt(px(6.)).text_color(rgba(p.muted)).child(
                    "На клавишах подписана своя точка срабатывания в миллиметрах. Синим отмечены те, что отличаются от остальных.",
                ),
            );
        };
        let travel = editor.draft.travel(first);
        let deepest = f32::from(editor.draft.board.travel_max);
        let rapid = travel.press > 0;
        let disabled = self.busy;
        let gauge = div()
            .flex_none()
            .relative()
            .w(px(64.))
            .h(px(180.))
            .rounded(px(20.))
            .overflow_hidden()
            .bg(rgba(p.field))
            .child(
                div()
                    .absolute()
                    .top_0()
                    .left_0()
                    .w_full()
                    .h(relative(f32::from(travel.actuation) / deepest))
                    .rounded_t(px(20.))
                    .bg(rgba(p.depth)),
            );
        let presets = PRESETS.map(|(label, depth)| {
            self.button(
                label,
                label,
                Look::Choice(travel.actuation == depth),
                !disabled,
                cx,
                move |hub, window, cx| {
                    hub.edit_keyboard(cx, |e| e.edit_travel(|t| t.actuation = depth));
                    hub.keyboard
                        .iter_mut()
                        .for_each(|e| e.show_selected(window, cx));
                },
            )
            .when(travel.actuation != depth, |d| d.bg(rgba(p.field)))
        });
        let hints = div()
            .flex()
            .justify_between()
            .text_size(px(13.))
            .text_color(rgba(p.muted))
            .child("Чувствительнее")
            .child("Меньше случайных нажатий");
        let actuation = div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .gap(px(10.))
            .child(title("Точка срабатывания"))
            .child(
                div()
                    .text_size(px(26.))
                    .font_weight(FontWeight::BOLD)
                    .child(match travel.actuation {
                        0 => "не задана".into(),
                        v => format!("{} мм", millimetres(v)),
                    }),
            )
            .child(
                div().h(px(24.)).flex().child(
                    Slider::new(&editor.actuation)
                        .disabled(disabled)
                        .accessibility_label("Точка срабатывания, сотые доли миллиметра"),
                ),
            )
            .child(hints)
            .child(div().flex().gap(px(8.)).children(presets));
        let switch = self.switch("Rapid trigger", rapid, cx, move |hub, window, cx| {
            let value = if rapid { 0 } else { RAPID_DEFAULT };
            hub.edit_keyboard(cx, |e| {
                e.edit_travel(|t| {
                    t.press = value;
                    t.release = value;
                })
            });
            hub.keyboard
                .iter_mut()
                .for_each(|e| e.show_selected(window, cx));
        });
        let slider = |label: &'static str, value: u16, state: &Entity<SliderState>| {
            div()
                .flex()
                .flex_col()
                .child(format!("{label}: {} мм", millimetres(value)))
                .child(
                    div().h(px(30.)).flex().child(
                        Slider::new(state)
                            .disabled(disabled)
                            .accessibility_label(format!("{label}, сотые доли миллиметра")),
                    ),
                )
        };
        let rapid_column = div()
            .flex_none()
            .w(relative(0.36))
            .flex()
            .flex_col()
            .gap(px(10.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .child(switch)
                    .child(title("Rapid trigger")),
            )
            .child(
                div()
                    .text_color(rgba(p.muted))
                    .child("Клавиша срабатывает снова, как только меняет направление."),
            )
            .when(rapid, |d| {
                d.child(slider("Нажатие", travel.press, &editor.press))
                    .child(slider("Отпускание", travel.release, &editor.release))
            });
        div()
            .flex()
            .items_start()
            .gap(px(32.))
            .child(gauge)
            .child(actuation)
            .child(rapid_column)
    }

    fn keys_panel(&self, editor: &KeyboardEditor, cx: &mut Context<Self>) -> Div {
        let p = self.glass.palette;
        let layer = self.choice(
            "layer",
            LAYERS
                .iter()
                .map(|&(v, label)| (label.into(), v == editor.layer)),
            |hub, i, _, cx| {
                hub.edit_keyboard(cx, |e| {
                    e.layer = LAYERS[i].0;
                    Ok(())
                })
            },
            cx,
        );
        let now = match editor.selected[..] {
            [] => "Сначала выбери клавиши на схеме".into(),
            [slot] => format!("Сейчас: {}", editor.draft.function(editor.layer, slot)),
            _ => "Одна функция на все выбранные".into(),
        };
        let reset = self.button(
            "reset",
            "Вернуть заводское",
            Look::Plain,
            !self.busy && !editor.selected_remaps().is_empty(),
            cx,
            |hub, _, cx| {
                hub.edit_keyboard(cx, |e| {
                    for slot in e.selected_remaps() {
                        e.draft.reset_key(e.layer, slot);
                    }
                    Ok(())
                })
            },
        );
        let search = div()
            .flex_none()
            .w(px(240.))
            .h(px(40.))
            .px(px(8.))
            .flex()
            .items_center()
            .rounded(px(20.))
            .bg(rgba(p.field))
            .child(
                Input::new(&editor.search)
                    .appearance(false)
                    .aria_label("Найти функцию"),
            );
        let query = editor.search.read(cx).value().trim().to_lowercase();
        let enabled = !self.busy && !editor.selected.is_empty();
        let targets: Vec<(String, [u8; 4])> = keyboard::targets()
            .map(|(label, action)| (label.to_owned(), action))
            .chain(editor.draft.macro_targets())
            .collect();
        let groups = [
            "Макросы",
            "Медиа",
            "Навигация",
            "F1–F12",
            "Клавиши",
            "Буквы, цифры и знаки",
            "Цифровой блок",
        ];
        let groups: Vec<Div> = groups
            .into_iter()
            .filter_map(|name| {
                let buttons: Vec<_> = targets
                    .iter()
                    .filter(|t| group(&t.0, t.1) == name && t.0.to_lowercase().contains(&query))
                    .map(|&(ref label, action)| {
                        let assign = move |hub: &mut Hub, _: &mut Window, cx: &mut Context<Hub>| {
                            hub.edit_keyboard(cx, |e| {
                                e.selected
                                    .iter()
                                    .try_for_each(|&slot| e.draft.remap(e.layer, slot, action))
                            })
                        };
                        self.button(
                            SharedString::from(format!("target-{label}")),
                            label.clone(),
                            Look::Plain,
                            enabled,
                            cx,
                            assign,
                        )
                        .px(px(14.))
                    })
                    .collect();
                (!buttons.is_empty()).then(|| {
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(6.))
                        .child(div().text_color(rgba(p.muted)).child(name))
                        .child(div().flex().flex_wrap().gap(px(6.)).children(buttons))
                })
            })
            .collect();
        let empty = groups.is_empty();
        div()
            .flex()
            .flex_col()
            .gap(px(14.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(14.))
                    .child(layer)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(SharedString::from(now)),
                    )
                    .child(search)
                    .child(reset),
            )
            .children(groups)
            .when(empty, |d| d.child("Такой функции нет"))
    }

    fn light_panel(&self, editor: &KeyboardEditor, cx: &mut Context<Self>) -> Div {
        let p = self.glass.palette;
        let light = editor.draft.light();
        let current = EFFECTS.iter().find(|e| e.id == light.effect);
        let board = editor.draft.board;
        // Одноцветной подсветке раскраска и радужные эффекты недоступны
        let effects = EFFECTS.iter().filter(|e| {
            let colorful = !e.has_color && e.id != keyboard::EFFECT_OFF;
            !(board.one_color && (colorful || e.id == EFFECT_BY_KEY))
        });
        let effects = effects.map(|effect| {
            let on = effect.id == light.effect;
            self.button(
                ("effect", usize::from(effect.id)),
                effect.name,
                Look::Choice(on),
                !self.busy,
                cx,
                |hub, window, cx| {
                    hub.edit_light(cx, |l| l.effect = effect.id);
                    hub.keyboard
                        .iter_mut()
                        .for_each(|e| e.show_selected(window, cx));
                },
            )
            .when(!on, |d| d.bg(rgba(p.field)))
        });
        let effects = div().flex().flex_wrap().gap(px(8.)).children(effects);
        let brightness = self.choice(
            "brightness",
            keyboard::BRIGHTNESS.map(|v| (v.to_string().into(), v == light.brightness)),
            |hub, i, _, cx| {
                hub.edit_light(cx, |l| {
                    l.brightness = keyboard::BRIGHTNESS.start() + i as u8
                })
            },
            cx,
        );
        let speed = self.choice(
            "speed",
            keyboard::SPEED.map(|v| (v.to_string().into(), v == light.speed)),
            |hub, i, _, cx| hub.edit_light(cx, |l| l.speed = keyboard::SPEED.start() + i as u8),
            cx,
        );
        let direction = self.choice(
            "direction",
            [("Прямое", false), ("Обратное", true)]
                .into_iter()
                .map(|(label, reverse)| (label.into(), reverse == light.reverse)),
            |hub, i, _, cx| hub.edit_light(cx, |l| l.reverse = i == 1),
            cx,
        );
        let by_key = light.effect == EFFECT_BY_KEY;
        let enabled = !self.busy && (!by_key || !editor.selected.is_empty());
        let color = editor.color();
        let swatches = COLORS.map(|(name, value)| {
            let on = color == Some(value);
            div()
                .id(name)
                .role(Role::Button)
                .aria_label(name)
                .aria_toggled(Toggled::from(on))
                .flex_none()
                .size(px(40.))
                .p(px(4.))
                .rounded(px(20.))
                .border_2()
                .border_color(rgba(if on { p.ink } else { 0 }))
                .child(div().size_full().rounded(px(14.)).bg(gpui_color(value)))
                .when(!enabled, |d| d.opacity(0.45))
                .when(enabled, |d| {
                    d.focusable()
                        .tab_index(0)
                        .focus_visible(|s| s.border_color(rgba(p.muted)))
                        .cursor_pointer()
                        .on_click(cx.listener(move |hub, _, window, cx| {
                            hub.paint(cx, Some(value));
                            hub.keyboard
                                .iter_mut()
                                .for_each(|e| e.show_selected(window, cx));
                        }))
                })
        });
        let no_color = self
            .button(
                "no-color",
                if by_key {
                    "Погасить"
                } else {
                    "Разноцветный"
                },
                Look::Choice(!by_key && color.is_none()),
                enabled,
                cx,
                |hub, _, cx| hub.paint(cx, None),
            )
            .when(by_key || color.is_some(), |d| d.bg(rgba(p.field)));
        let colors = div()
            .flex()
            .flex_1()
            .min_w_0()
            .items_center()
            .gap(px(4.))
            .child(no_color)
            .children(swatches)
            .child(
                div()
                    .flex_1()
                    .max_w(px(300.))
                    .pl(px(14.))
                    .flex()
                    .flex_col()
                    .when(!enabled, |d| d.opacity(0.45))
                    .child(
                        div().h(px(22.)).flex().child(
                            Slider::new(&editor.hue)
                                .disabled(!enabled)
                                .accessibility_label("Оттенок, градусы"),
                        ),
                    )
                    .child(
                        div()
                            .h(px(6.))
                            .flex()
                            .children((0..6).map(|i| rainbow(i as f32 * 60.))),
                    ),
            );
        let colors = row(
            if by_key {
                "Цвет клавиш"
            } else {
                "Цвет"
            },
            colors,
        );
        div()
            .flex()
            .flex_col()
            .gap(px(14.))
            .child(effects)
            .when(
                current.is_some_and(|e| e.has_color) && !board.one_color,
                |d| d.child(colors),
            )
            .when(
                light.effect != keyboard::EFFECT_OFF && board.dimmable,
                |d| d.child(row("Яркость", brightness)),
            )
            .when(
                current.is_some_and(|e| e.has_speed) && board.dimmable,
                |d| d.child(row("Скорость", speed)),
            )
            .when(current.is_some_and(|e| e.has_direction), |d| {
                d.child(row("Направление", direction))
            })
    }

    fn settings_panel(&self, editor: &KeyboardEditor, cx: &mut Context<Self>) -> Div {
        let now = editor.draft.polling_hz();
        let rates = editor.draft.board.rates;
        let polling = self.choice(
            "keyboard-polling",
            rates
                .iter()
                .map(|&hz| (hz.to_string().into(), Some(hz) == now)),
            |hub, i, _, cx| {
                hub.edit_keyboard(cx, |e| {
                    e.draft.set_polling(rates[i]);
                    Ok(())
                })
            },
            cx,
        );
        let minutes = editor.draft.sleep_minutes();
        let sleep = self.choice(
            "keyboard-sleep",
            keyboard::SLEEP
                .iter()
                .map(|&m| (m.to_string().into(), m == minutes)),
            |hub, i, _, cx| {
                hub.edit_keyboard(cx, |e| {
                    e.draft.set_sleep(keyboard::SLEEP[i]);
                    Ok(())
                })
            },
            cx,
        );
        div()
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(row("Опрос, Гц", polling))
            .when(editor.draft.by_radio, |d| {
                d.child(row("Сон через, мин", sleep))
            })
            .children(self.service_rows(cx))
    }

    pub fn restore_keyboard(&mut self, backup: &Path, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(editor) = &self.keyboard {
            match keyboard::load_backup(backup, &editor.base) {
                Ok(memory) => self.write_keyboard(Some(memory), window, cx),
                Err(e) => self.fail(e, cx),
            }
        }
    }

    /// Записывает `wanted`, а без него правки с экрана.
    pub fn write_keyboard(
        &mut self,
        wanted: Option<Memory>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(editor) = &self.keyboard {
            let base = Box::new(editor.base.clone());
            let wanted = Box::new(wanted.unwrap_or_else(|| editor.draft.clone()));
            self.run(Some(Write::Keyboard { base, wanted }), window, cx);
        }
    }
}
