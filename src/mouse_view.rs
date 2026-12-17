//! Экран настроек мыши.

use crate::{Hub, Look, glass, mouse, rebase, row, scrolling, title};
use gpui::{
    Context, Div, Entity, FontWeight, Image, ImageFormat, Role, SharedString, Subscription,
    Toggled, Window, div, img, prelude::*, px, relative, rgba,
};
use gpui_component::{
    Disableable,
    input::{InputEvent, InputState, NumberInput},
    slider::{Slider, SliderEvent, SliderState, ValueMapping},
};
use mouse::{DPI_MIN, Mouse, Settings};
use std::sync::{Arc, LazyLock};

#[derive(Clone, Copy, PartialEq)]
enum Section {
    Dpi,
    Sensor,
    Buttons,
    Macros,
    Settings,
}

const SECTIONS: [(Section, &str); 5] = [
    (Section::Dpi, "DPI"),
    (Section::Sensor, "Сенсор"),
    (Section::Buttons, "Кнопки"),
    (Section::Macros, "Макросы"),
    (Section::Settings, "Параметры"),
];
/// Фото мыши высотой 384.
pub struct Photo {
    image: Arc<Image>,
    width: f32,
    /// Где на нём кнопки в порядке модели. Кнопка DPI снизу, на фото её нет.
    spots: [(f32, f32); 5],
}

impl Photo {
    fn new(png: &[u8], width: f32, spots: [(f32, f32); 5]) -> Self {
        let image = Arc::new(Image::from_bytes(ImageFormat::Png, png.to_vec()));
        Self {
            image,
            width,
            spots,
        }
    }

    /// Колонка слева от настроек, метки кнопок лежат поверх фото.
    pub fn column<E: IntoElement>(&self, marks: impl IntoIterator<Item = E>) -> Div {
        let picture = div()
            .relative()
            .w(px(self.width))
            .h(px(384.))
            .child(img(self.image.clone()).w(px(self.width)).h(px(384.)))
            .children(marks);
        div()
            .flex_none()
            .w(px(230.))
            .pt(px(10.))
            .flex()
            .justify_center()
            .child(picture)
    }
}

static AURORA: LazyLock<Photo> = LazyLock::new(|| {
    let spots = [(50., 70.), (150., 70.), (100., 70.), (6., 195.), (6., 125.)];
    Photo::new(include_bytes!("../assets/aurora.png"), 200., spots)
});
/// У Pro и SE один корпус.
static ERGO: LazyLock<Photo> = LazyLock::new(|| {
    let spots = [
        (46., 75.),
        (165., 75.),
        (103., 60.),
        (10., 200.),
        (8., 132.),
    ];
    Photo::new(include_bytes!("../assets/ergo.png"), 215., spots)
});
/// Передняя боковая у неё в памяти раньше задней.
static NOVA: LazyLock<Photo> = LazyLock::new(|| {
    let spots = [(46., 75.), (158., 75.), (103., 60.), (5., 140.), (6., 196.)];
    Photo::new(include_bytes!("../assets/nova.png"), 203., spots)
});

/// По подписи семейства в доке. Для клавиатур фото нет, там схема.
pub fn photo(family: &str) -> Option<&'static Photo> {
    match family {
        "Aurora" => Some(&AURORA),
        "Ergo" => Some(&ERGO),
        "Nova" => Some(&NOVA),
        _ => None,
    }
}

pub struct MouseEditor {
    base: Settings,
    /// Непонятный ввод хранится как 0 DPI, его не пропустит проверка.
    pub draft: Settings,
    /// Ползунок и поле на каждую ступень, выключенные тоже.
    dpi: Vec<(Entity<SliderState>, Entity<InputState>)>,
    debounce: Entity<SliderState>,
    /// Больше не даст кабель или приёмник.
    max_polling: u16,
    section: Section,
    /// Кнопка, которой назначают действие или макрос.
    pub button: usize,
    _events: Vec<Subscription>,
}

impl MouseEditor {
    pub fn new(mouse: &Mouse, window: &mut Window, cx: &mut Context<Hub>) -> Self {
        let settings = &mouse.settings;
        let model = settings.model;
        let (min, max) = (DPI_MIN as f32, model.max_dpi as f32);
        let mut events = Vec::new();
        let last = *settings.stages.last().unwrap_or(&800);
        let count = settings.stages.len().max(model.stages);
        let dpi = (0..count)
            .map(|i| {
                let value = *settings.stages.get(i).unwrap_or(&last);
                let slider = cx.new(|_| {
                    SliderState::new()
                        .min(min)
                        .max(max)
                        .step(min)
                        .mapping(ValueMapping::Logarithmic)
                        .default_value(value as f32)
                });
                let input = cx.new(|cx| {
                    InputState::new(window, cx)
                        .min(min.into())
                        .max(max.into())
                        .step(f64::from(min))
                        .default_value(value.to_string())
                });
                events.push(cx.subscribe_in(
                    &slider,
                    window,
                    move |hub, _, event: &SliderEvent, window, cx| {
                        if let (SliderEvent::Change(v), Some(e)) = (event, &mut hub.mouse) {
                            let value = model.snap_dpi(v.end());
                            e.draft.stages[i] = value;
                            e.dpi[i].1.update(cx, |input, cx| {
                                input.set_value(value.to_string(), window, cx)
                            });
                            cx.notify();
                        }
                    },
                ));
                events.push(cx.subscribe_in(
                    &input,
                    window,
                    move |hub, input, event: &InputEvent, window, cx| {
                        if let (InputEvent::Change, Some(e)) = (event, &mut hub.mouse) {
                            let value = input.read(cx).value().trim().parse().unwrap_or(0);
                            e.draft.stages[i] = value;
                            let shown = (value as f32).clamp(min, max);
                            e.dpi[i]
                                .0
                                .update(cx, |slider, cx| slider.set_value(shown, window, cx));
                            cx.notify();
                        }
                    },
                ));
                (slider, input)
            })
            .collect();
        let debounce = cx.new(|_| {
            SliderState::new()
                .max(mouse::DEBOUNCE_MAX.into())
                .step(1.)
                .default_value(f32::from(settings.debounce_ms))
        });
        events.push(cx.subscribe(&debounce, |hub, _, event: &SliderEvent, cx| {
            if let (SliderEvent::Change(v), Some(e)) = (event, &mut hub.mouse) {
                e.draft.debounce_ms = v.end().round() as u8;
                cx.notify();
            }
        }));
        Self {
            base: settings.clone(),
            draft: settings.clone(),
            dpi,
            debounce,
            max_polling: mouse.max_polling,
            section: Section::Dpi,
            button: 4,
            _events: events,
        }
    }

    pub fn dirty(&self) -> bool {
        self.draft != self.base
    }

    pub fn settings(&self) -> Result<Settings, String> {
        self.draft.validate()?;
        Ok(self.draft.clone())
    }

    /// Показывает профиль как незаписанные правки.
    pub fn load(
        &mut self,
        bytes: &[u8],
        window: &mut Window,
        cx: &mut Context<Hub>,
    ) -> Result<(), String> {
        let settings = Settings::parse(self.draft.model, bytes)?;
        settings.validate()?;
        if settings.stages.len() > self.dpi.len() {
            return Err("В профиле больше ступеней DPI, чем у этой мыши".into());
        }
        self.draft = settings;
        self.show(window, cx);
        Ok(())
    }

    pub fn refresh(
        &mut self,
        fresh: &Mouse,
        keep: bool,
        window: &mut Window,
        cx: &mut Context<Hub>,
    ) {
        self.max_polling = fresh.max_polling;
        if keep {
            self.draft.keep_edits(&self.base, &fresh.settings);
        }
        rebase(&mut self.base, &mut self.draft, &fresh.settings, keep);
        self.show(window, cx);
    }

    pub fn undo(&mut self, window: &mut Window, cx: &mut Context<Hub>) {
        self.draft = self.base.clone();
        self.show(window, cx);
    }

    /// Переносит правки в ползунки и поля.
    fn show(&mut self, window: &mut Window, cx: &mut Context<Hub>) {
        for ((slider, input), &dpi) in self.dpi.iter().zip(&self.draft.stages) {
            // Недописанное число остаётся в поле как есть
            if dpi > 0 {
                slider.update(cx, |s, cx| s.set_value(dpi as f32, window, cx));
                input.update(cx, |s, cx| s.set_value(dpi.to_string(), window, cx));
            }
        }
        let debounce = f32::from(self.draft.debounce_ms);
        self.debounce
            .update(cx, |s, cx| s.set_value(debounce, window, cx));
    }

    fn set_stage_count(&mut self, count: usize, cx: &Context<Hub>) {
        self.draft.stages.truncate(count);
        while self.draft.stages.len() < count {
            let text = self.dpi[self.draft.stages.len()].1.read(cx).value();
            self.draft.stages.push(text.trim().parse().unwrap_or(0));
        }
        self.draft.active_stage = self.draft.active_stage.min(count as u8 - 1);
    }
}

type Flag = fn(&mut Settings) -> &mut bool;

impl Hub {
    pub fn mouse_sections(&self, editor: &MouseEditor, cx: &mut Context<Self>) -> Div {
        self.tabs(
            SECTIONS.map(|(section, label)| (label, section == editor.section)),
            |hub, i, _| {
                if let Some(e) = &mut hub.mouse {
                    e.section = SECTIONS[i].0;
                }
            },
            cx,
        )
    }

    fn flag(&self, label: &'static str, on: bool, flag: Flag, cx: &mut Context<Self>) -> Div {
        div().child(self.switch(label, on, cx, move |hub, _, _| {
            if let Some(e) = &mut hub.mouse {
                *flag(&mut e.draft) = !on;
            }
        }))
    }

    /// Выбор одного варианта в настройках мыши.
    fn mouse_choice(
        &self,
        id: &'static str,
        options: impl Iterator<Item = (SharedString, bool)>,
        pick: impl Fn(&mut MouseEditor, usize, &Context<Hub>) + Clone + 'static,
        cx: &mut Context<Self>,
    ) -> Div {
        let pick = move |hub: &mut Hub, i, _: &mut Window, cx: &mut Context<Hub>| {
            if let Some(editor) = &mut hub.mouse {
                pick(editor, i, cx);
            }
        };
        self.choice(id, options, pick, cx)
    }

    pub fn mouse_page(&self, editor: &MouseEditor, cx: &mut Context<Self>) -> Div {
        let p = self.glass.palette;
        let draft = &editor.draft;
        let model = draft.model;
        let count = self.mouse_choice(
            "count",
            (1..=editor.dpi.len()).map(|n| (n.to_string().into(), n == draft.stages.len())),
            |e, i, cx| e.set_stage_count(i + 1, cx),
            cx,
        );
        let stages: Vec<Div> = editor.dpi[..draft.stages.len()]
            .iter()
            .enumerate()
            .map(|(i, (slider, input))| {
                let active = i == usize::from(draft.active_stage);
                let number = self
                    .button(
                        ("stage", i),
                        (i + 1).to_string(),
                        Look::Choice(active),
                        !self.busy,
                        cx,
                        move |hub, _, _| {
                            if let Some(e) = &mut hub.mouse {
                                e.draft.active_stage = i as u8;
                            }
                        },
                    )
                    .aria_label(format!("Сделать активной ступень {}", i + 1))
                    .w(px(40.))
                    .px_0()
                    .justify_center()
                    .when(active, |d| {
                        d.bg(rgba(glass::ACCENT)).text_color(rgba(glass::WHITE))
                    })
                    .when(!active, |d| d.bg(rgba(p.field)));
                div()
                    .h(px(48.))
                    .flex()
                    .items_center()
                    .gap(px(18.))
                    .child(number)
                    .child(
                        Slider::new(slider)
                            .disabled(self.busy)
                            .accessibility_label(format!("DPI, ступень {}", i + 1)),
                    )
                    .child(
                        div()
                            .flex_none()
                            .w(px(96.))
                            .h(px(40.))
                            .flex()
                            .items_center()
                            .rounded(px(20.))
                            .bg(rgba(p.field))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(
                                NumberInput::new(input)
                                    .appearance(false)
                                    .stepper(false)
                                    .accessibility_label(format!("DPI, ступень {}", i + 1))
                                    .disabled(self.busy),
                            ),
                    )
            })
            .collect();
        // Записанная частота видна, даже если с этим подключением её уже не выбрать
        let rates: Vec<u16> = mouse::polling_rates()
            .filter(|&hz| hz <= editor.max_polling || hz == editor.base.polling_hz)
            .collect();
        let options: Vec<_> = rates
            .iter()
            .map(|&hz| (hz.to_string().into(), hz == draft.polling_hz))
            .collect();
        let polling = self.mouse_choice(
            "polling",
            options.into_iter(),
            move |e, i, _| e.draft.polling_hz = rates[i],
            cx,
        );
        let lod = self.mouse_choice(
            "lod",
            model
                .lod()
                .iter()
                .map(|&(v, label)| (label.into(), v == draft.lod)),
            |e, i, _| e.draft.lod = model.lod()[i].0,
            cx,
        );
        let sleep = self.mouse_choice(
            "sleep",
            mouse::SLEEP
                .iter()
                .map(|&(v, label)| (label.into(), v == draft.sleep)),
            |e, i, _| e.draft.sleep = mouse::SLEEP[i].0,
            cx,
        );
        let debounce = div()
            .flex()
            .flex_1()
            .max_w(px(420.))
            .h(px(44.))
            .items_center()
            .gap(px(18.))
            .child(
                Slider::new(&editor.debounce)
                    .disabled(self.busy)
                    .accessibility_label("Debounce, мс"),
            )
            .child(
                div()
                    .flex_none()
                    .w(px(56.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(format!("{} мс", draft.debounce_ms)),
            );

        let dpi_panel = self
            .glass
            .panel(28.)
            .flex_none()
            .px(px(24.))
            .py(px(18.))
            .flex()
            .flex_col()
            .gap(px(4.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .pb(px(8.))
                    .child(title("Ступени DPI"))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(12.))
                            .child(div().text_color(rgba(p.muted)).child("Сколько ступеней"))
                            .child(count),
                    ),
            )
            .children(stages);
        let hint = |text| div().text_color(rgba(p.muted)).child(text);
        let rows = match editor.section {
            Section::Dpi => vec![row("Опрос, Гц", polling)],
            Section::Sensor => {
                let mode = self.mouse_choice(
                    "sensor-mode",
                    mouse::SENSOR_MODES
                        .iter()
                        .map(|&(v, label)| (label.into(), v == draft.sensor_mode)),
                    |e, i, _| e.draft.sensor_mode = mouse::SENSOR_MODES[i].0,
                    cx,
                );
                let boost_time = self.mouse_choice(
                    "boost-time",
                    mouse::SLEEP
                        .iter()
                        .map(|&(v, label)| (label.into(), v == draft.boost_time)),
                    |e, i, _| e.draft.boost_time = mouse::SLEEP[i].0,
                    cx,
                );
                let sync = self.flag("Motion Sync", draft.motion_sync, |s| &mut s.motion_sync, cx);
                let ripple = self.flag("Сглаживание", draft.ripple, |s| &mut s.ripple, cx);
                let snap = self.flag("Прямые линии", draft.angle_snap, |s| &mut s.angle_snap, cx);
                let boost = self.flag("Максимум", draft.boost, |s| &mut s.boost, cx);
                let lod = (!model.lod().is_empty()).then(|| row("Высота отрыва", lod));
                let sync = model.has_motion_sync().then(|| {
                    row("Motion Sync", sync).child(hint(
                        "Снимает движение в такт опросу: ровнее, но чуть позже",
                    ))
                });
                let common = [
                    row("Сглаживание", ripple)
                        .child(hint("Убирает дрожание курсора на быстрых движениях")),
                    row("Прямые линии", snap).child(hint(
                        "Выравнивает почти прямые движения. Для игр лучше выключить",
                    )),
                    row("Режим", mode).when(draft.polling_hz >= mouse::FAST_POLLING, |d| {
                        d.child(hint("От 2000 Гц всегда производительный"))
                    }),
                    row("Максимум", boost).child(hint(
                        "После движения сенсор какое-то время работает в полную силу",
                    )),
                ];
                lod.into_iter()
                    .chain(sync)
                    .chain(common)
                    .chain(draft.boost.then(|| row("Держать", boost_time)))
                    .collect()
            }
            Section::Buttons => vec![self.buttons_panel(editor, cx)],
            Section::Macros => vec![self.mouse_macros(cx)],
            Section::Settings => [row("Debounce", debounce), row("Сон через", sleep)]
                .into_iter()
                .chain(self.service_rows(cx))
                .collect(),
        };
        let rows = div().flex().flex_col().gap(px(12.)).children(rows);
        let photo = photo(model.short);
        let marked = matches!(editor.section, Section::Buttons | Section::Macros);
        let spots = photo.filter(|_| marked).map(|p| p.spots);
        let spots = spots.into_iter().flatten().enumerate();
        let spots = spots.map(|(i, (x, y))| {
            let on = i == editor.button;
            div()
                .id(("spot", i))
                .role(Role::Button)
                .aria_label(model.buttons[i].0)
                .aria_toggled(Toggled::from(on))
                .absolute()
                .left(px(x - 14.))
                .top(px(y - 14.))
                .size(px(28.))
                .rounded(px(14.))
                .flex()
                .items_center()
                .justify_center()
                .border_2()
                .border_color(rgba(glass::WHITE))
                .bg(rgba(if on { glass::ACCENT } else { 0x1b2a33e6 }))
                .text_color(rgba(glass::WHITE))
                .text_size(px(13.))
                .font_weight(FontWeight::BOLD)
                .cursor_pointer()
                .child((i + 1).to_string())
                .on_click(cx.listener(move |hub, _, _, cx| {
                    if let Some(e) = &mut hub.mouse {
                        e.button = i;
                        cx.notify();
                    }
                }))
        });
        div()
            .size_full()
            .flex()
            .gap(px(24.))
            .children(photo.map(|p| p.column(spots)))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(14.))
                    .when(editor.section == Section::Dpi, |d| d.child(dpi_panel))
                    .child(
                        self.glass
                            .panel(28.)
                            .min_h_0()
                            .flex()
                            .flex_col()
                            .child(scrolling(rows)),
                    ),
            )
    }

    /// Кнопки мыши с их действиями, одна выбрана.
    pub fn button_cards(&self, editor: &MouseEditor, cx: &mut Context<Self>) -> Div {
        let p = self.glass.palette;
        let buttons = editor.draft.model.buttons.iter().enumerate();
        let buttons = buttons.map(|(i, (name, _))| {
            let on = i == editor.button;
            let action = mouse::action_name(editor.draft.buttons[i]);
            self.button(
                ("mouse-button", i),
                format!("{}. {name}", i + 1),
                Look::Choice(on),
                true,
                cx,
                move |hub, _, _| {
                    if let Some(e) = &mut hub.mouse {
                        e.button = i;
                    }
                },
            )
            .aria_label(format!("{name}: {action}"))
            .w(relative(0.32))
            .h(px(60.))
            .flex_col()
            .items_start()
            .justify_center()
            .when(!on, |d| d.bg(rgba(p.field)))
            .when(on, |d| d.border_color(rgba(p.ink)))
            .child(
                div()
                    .max_w_full()
                    .truncate()
                    .text_size(px(13.))
                    .font_weight(FontWeight::NORMAL)
                    .child(action),
            )
        });
        div().flex().flex_wrap().gap(px(8.)).children(buttons)
    }

    fn buttons_panel(&self, editor: &MouseEditor, cx: &mut Context<Self>) -> Div {
        let p = self.glass.palette;
        let now = editor.draft.buttons[editor.button];
        let groups = ["Клики", "Прокрутка", "DPI", "Другое"].map(|group| {
            let actions =
                mouse::ACTIONS
                    .iter()
                    .filter(|a| a.0 == group)
                    .map(|&(_, label, action)| {
                        self.button(
                            label,
                            label,
                            Look::Choice(action == now),
                            !self.busy,
                            cx,
                            move |hub, _, _| {
                                if let Some(e) = &mut hub.mouse {
                                    e.draft.set_action(e.button, action);
                                }
                            },
                        )
                        .px(px(14.))
                        .when(action != now, |d| d.bg(rgba(p.field)))
                    });
            div()
                .flex()
                .flex_col()
                .gap(px(6.))
                .child(div().text_color(rgba(p.muted)).child(group))
                .child(div().flex().flex_wrap().gap(px(6.)).children(actions))
        });
        let factory = editor.draft.model.buttons.map(|b| b.1);
        let reset = self.button(
            "factory-buttons",
            "Вернуть заводские",
            Look::Plain,
            !self.busy && editor.draft.buttons != factory,
            cx,
            move |hub, _, _| {
                if let Some(e) = &mut hub.mouse {
                    e.draft.buttons = factory;
                    e.draft.macros = Default::default();
                }
            },
        );
        div()
            .flex()
            .flex_col()
            .gap(px(14.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(title("Выбери кнопку и действие"))
                    .child(reset),
            )
            .child(self.button_cards(editor, cx))
            .children(groups)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_mouse_has_a_photo() {
        for model in &mouse::MODELS {
            let photo = photo(model.short).expect(model.name);
            let [.., fourth, fifth] = photo.spots;
            let fourth_is_rear = model.buttons[3].0 == "Боковая задняя";
            assert_eq!(fourth.1 > fifth.1, fourth_is_rear, "{}", model.name);
        }
    }
}
