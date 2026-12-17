//! Запись и правка макроса, общие для мыши и клавиатуры.

use crate::{
    Hub, Look, Tab,
    macros::{self, Event, Input, STEP_PAUSE},
    mouse, title,
};
use gpui::{
    App, Context, Div, Entity, FocusHandle, FontWeight, Modifiers, SharedString, Subscription,
    Window, div, prelude::*, px, rgba,
};
use gpui_component::{
    Disableable,
    input::{InputEvent, InputState, NumberInput},
};
use std::time::Instant;

/// Чей макрос: у мыши номер кнопки, у клавиатуры номер макроса.
type Target = (Tab, u8);

/// Система не различает левые и правые, записываются левые.
fn modifiers(m: &Modifiers) -> [(u8, bool); 4] {
    [
        (0xE0, m.control),
        (0xE1, m.shift),
        (0xE2, m.alt),
        (0xE3, m.platform),
    ]
}

fn usage(key: &str, cx: &App) -> Option<u8> {
    let layout = cx.keyboard_layout();
    let russian = layout.id().ends_with("0419") || layout.name().contains("Russian");
    macros::usage(key, russian)
}

pub struct MacroEditor {
    focus: FocusHandle,
    pause: Entity<InputState>,
    /// Выбранный шаг. Действует, только пока открыт тот же макрос.
    step: Option<(Target, usize)>,
    recording: Option<Recording>,
    _events: Subscription,
}

struct Recording {
    target: Target,
    limit: usize,
    tape: Tape,
    _events: [Subscription; 2],
}

struct Tape {
    events: Vec<Event>,
    held: Vec<u8>,
    last: Option<Instant>,
}

impl Tape {
    fn new() -> Self {
        Self {
            events: Vec::new(),
            held: Vec::new(),
            last: None,
        }
    }

    /// `false`, если нажатие уже не поместится вместе со всеми отпусканиями.
    fn key(&mut self, usage: u8, press: bool, limit: usize, now: Instant) -> bool {
        // Автоповтор и отпускание клавиши, зажатой до записи
        if self.held.contains(&usage) == press {
            return true;
        }
        if press {
            if self.events.len() + self.held.len() + 2 > limit {
                return false;
            }
            self.held.push(usage);
        } else {
            self.held.retain(|&k| k != usage);
        }
        let pause = self.last.map_or(0, |last| (now - last).as_millis());
        self.last = Some(now);
        self.events.push(Event {
            input: Input::Key(usage),
            press,
            pause: pause.try_into().unwrap_or(u16::MAX),
        });
        true
    }

    /// Отпускает всё, что осталось зажатым.
    fn finish(mut self, limit: usize, now: Instant) -> Vec<Event> {
        for usage in std::mem::take(&mut self.held).into_iter().rev() {
            self.held = vec![usage];
            self.key(usage, false, limit, now);
        }
        self.events
    }
}

impl MacroEditor {
    pub fn new(window: &mut Window, cx: &mut Context<Hub>) -> Self {
        let pause = cx.new(|cx| {
            InputState::new(window, cx)
                .min(0.)
                .max(u16::MAX.into())
                .step(10.)
        });
        let events = cx.subscribe(&pause, |hub, input, event: &InputEvent, cx| {
            if !matches!(event, InputEvent::Change) {
                return;
            }
            let Some((target, step)) = hub.macros.step.filter(|s| Some(s.0) == hub.target()) else {
                return;
            };
            match input.read(cx).value().trim().parse() {
                Ok(pause) => {
                    let mut events = hub.macro_events(target);
                    if let Some(event) = events.get_mut(step) {
                        event.pause = pause;
                        hub.set_macro_events(target, events, cx);
                    }
                }
                Err(_) => hub.fail(format!("Пауза бывает от 0 до {} мс", u16::MAX), cx),
            }
        });
        Self {
            focus: cx.focus_handle(),
            pause,
            step: None,
            recording: None,
            _events: events,
        }
    }
}

impl Hub {
    fn target(&self) -> Option<Target> {
        let index = match self.tab {
            Tab::Mouse => self.mouse.as_ref()?.button as u8,
            Tab::Keyboard => self.keyboard.as_ref()?.macro_id,
        };
        Some((self.tab, index))
    }

    fn macro_events(&self, (tab, index): Target) -> Vec<Event> {
        match tab {
            Tab::Mouse => {
                let editor = self.mouse.as_ref();
                editor.and_then(|e| e.draft.macros[usize::from(index)].clone())
            }
            Tab::Keyboard => self.keyboard.as_ref().map(|e| e.draft.macro_events(index)),
        }
        .unwrap_or_default()
    }

    fn set_macro_events(
        &mut self,
        (tab, index): Target,
        events: Vec<Event>,
        cx: &mut Context<Self>,
    ) {
        match tab {
            Tab::Mouse => {
                if let Some(e) = &mut self.mouse {
                    e.draft.set_macro(index.into(), events);
                }
                self.message = None;
            }
            Tab::Keyboard => self.edit_keyboard(cx, |e| e.draft.set_macro(index, &events)),
        }
        cx.notify();
    }

    /// Меняет открытый макрос.
    fn edit_macro(&mut self, cx: &mut Context<Self>, edit: impl FnOnce(&mut Vec<Event>)) {
        if let Some(target) = self.target() {
            let mut events = self.macro_events(target);
            edit(&mut events);
            self.set_macro_events(target, events, cx);
        }
    }

    fn start_recording(&mut self, limit: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(target) = self.target() else {
            return;
        };
        let hub = cx.weak_entity();
        // Перехват раньше сочетаний окна: иначе Tab уводил бы фокус
        let keys = cx.intercept_keystrokes(move |event, _, cx| {
            if let Some(usage) = usage(&event.keystroke.key, cx) {
                hub.update(cx, |hub, cx| hub.record_key(usage, true, cx))
                    .ok();
                cx.stop_propagation();
            }
        });
        let focus = self.macros.focus.clone();
        focus.focus(window, cx);
        // Ушли в другое окно или щёлкнули мимо: отпускание клавиш сюда уже не придёт
        let blur = cx.on_blur(&focus, window, |hub, _, cx| hub.stop_recording(cx));
        self.message = None;
        self.macros.step = None;
        self.macros.recording = Some(Recording {
            target,
            limit,
            tape: Tape::new(),
            _events: [keys, blur],
        });
    }

    fn record_key(&mut self, usage: u8, press: bool, cx: &mut Context<Self>) {
        let Some(r) = &mut self.macros.recording else {
            return;
        };
        if !r.tape.key(usage, press, r.limit, Instant::now()) {
            self.stop_recording(cx);
            self.fail("Макрос заполнен, запись остановлена".into(), cx);
        }
        cx.notify();
    }

    fn stop_recording(&mut self, cx: &mut Context<Self>) {
        if let Some(r) = self.macros.recording.take() {
            let events = r.tape.finish(r.limit, Instant::now());
            // Ничего не нажали: прежний макрос остаётся
            if !events.is_empty() {
                self.set_macro_events(r.target, events, cx);
            }
            cx.notify();
        }
    }

    /// Запись, шаги и правка выбранного шага. `None`, если макрос не открыт.
    pub fn macro_panel(&self, limit: usize, cx: &mut Context<Self>) -> Option<Div> {
        let p = self.glass.palette;
        let target = self.target()?;
        let recording = self.macros.recording.as_ref();
        let events = match recording {
            Some(r) => r.tape.events.clone(),
            None => self.macro_events(target),
        };
        let idle = !self.busy && recording.is_none();
        let filled = idle && !events.is_empty();
        // Разные id: щелчок по «Остановить» не должен начать новую запись
        let record = match recording {
            Some(_) => self.button(
                "record-stop",
                "Остановить",
                Look::Main,
                true,
                cx,
                |hub, _, cx| hub.stop_recording(cx),
            ),
            None => self.button(
                "record",
                if events.is_empty() {
                    "Записать с клавиатуры"
                } else {
                    "Записать заново"
                },
                Look::Plain,
                !self.busy,
                cx,
                move |hub, window, cx| hub.start_recording(limit, window, cx),
            ),
        };
        let even = self.button(
            "even-pauses",
            format!("Все паузы по {STEP_PAUSE} мс"),
            Look::Plain,
            filled,
            cx,
            |hub, _, cx| {
                hub.macros.step = None;
                hub.edit_macro(cx, |events| {
                    events.iter_mut().skip(1).for_each(|e| e.pause = STEP_PAUSE)
                })
            },
        );
        let delete = self.button(
            "delete-macro",
            "Удалить макрос",
            Look::Plain,
            filled,
            cx,
            |hub, _, cx| hub.edit_macro(cx, Vec::clear),
        );
        let state = match (recording, events.len()) {
            (Some(_), _) => "Идёт запись: нажимай клавиши".into(),
            (None, 0) => "Макрос пуст".into(),
            (None, n) => format!("Шагов: {n} из {limit}"),
        };
        let step = self.macros.step.filter(|s| s.0 == target && idle);
        let chips = events.iter().enumerate().map(|(i, event)| {
            let on = step.is_some_and(|s| s.1 == i);
            let pause = event.pause;
            let action = if event.press {
                "нажать"
            } else {
                "отпустить"
            };
            let arrow = if event.press { "↓" } else { "↑" };
            let name = macros::name(event.input);
            self.button(
                ("step", i),
                format!("{arrow} {name}"),
                Look::Choice(on),
                idle,
                cx,
                move |hub, window, cx| {
                    hub.macros.step = Some((target, i));
                    hub.macros.pause.update(cx, |input, cx| {
                        input.set_value(pause.to_string(), window, cx)
                    });
                },
            )
            .opacity(1.)
            .aria_label(format!("Шаг {}: {action} {name}, пауза {pause} мс", i + 1))
            .h(px(54.))
            .px(px(14.))
            .flex_col()
            .items_start()
            .justify_center()
            .when(!on, |d| d.bg(rgba(p.field)))
            .when(!event.press, |d| d.text_color(rgba(p.muted)))
            .when(on, |d| d.border_color(rgba(p.ink)))
            .child(
                div()
                    .text_size(px(12.))
                    .font_weight(FontWeight::NORMAL)
                    .child(format!("{pause} мс")),
            )
        });
        let chips = div().flex().flex_wrap().gap(px(6.)).children(chips);
        let pause = step.map(|(_, i)| {
            let remove = self.button(
                "remove-step",
                "Убрать шаг",
                Look::Plain,
                true,
                cx,
                move |hub, _, cx| {
                    hub.macros.step = None;
                    hub.edit_macro(cx, |events| macros::remove(events, i));
                },
            );
            div()
                .flex()
                .items_center()
                .gap(px(12.))
                .child(title(format!("Пауза перед шагом {}, мс", i + 1)))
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
                            NumberInput::new(&self.macros.pause)
                                .appearance(false)
                                .stepper(false)
                                .accessibility_label("Пауза перед шагом, мс")
                                .disabled(self.busy),
                        ),
                )
                .child(remove)
                .child(
                    div()
                        .text_color(rgba(p.muted))
                        .child("Нажатие и отпускание убираются вместе"),
                )
        });
        let clicks = (target.0 == Tab::Mouse).then(|| {
            let buttons = macros::CLICKS.map(|(label, button)| {
                self.button(
                    SharedString::from(format!("add-{label}")),
                    label,
                    Look::Plain,
                    idle && events.len() + 2 <= limit,
                    cx,
                    move |hub, _, cx| {
                        hub.edit_macro(cx, |e| macros::tap(e, Input::Click(button)));
                    },
                )
                .px(px(14.))
            });
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(6.))
                .child(
                    div()
                        .pr(px(8.))
                        .text_color(rgba(p.muted))
                        .child("Добавить в конец"),
                )
                .children(buttons)
        });
        Some(
            div()
                .track_focus(&self.macros.focus)
                .capture_key_up(cx.listener(|hub, event: &gpui::KeyUpEvent, _, cx| {
                    if hub.macros.recording.is_none() {
                        return;
                    }
                    if let Some(usage) = usage(&event.keystroke.key, cx) {
                        hub.record_key(usage, false, cx);
                        cx.stop_propagation();
                    }
                }))
                .on_modifiers_changed(cx.listener(
                    |hub, event: &gpui::ModifiersChangedEvent, _, cx| {
                        for (usage, down) in modifiers(&event.modifiers) {
                            hub.record_key(usage, down, cx);
                        }
                    },
                ))
                .flex()
                .flex_col()
                .gap(px(12.))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(10.))
                        .child(record)
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(SharedString::from(state)),
                        )
                        .child(even)
                        .child(delete),
                )
                .when(!events.is_empty(), |d| d.child(chips))
                .children(pause)
                .children(clicks),
        )
    }

    pub fn mouse_macros(&self, cx: &mut Context<Self>) -> Div {
        let Some(editor) = &self.mouse else {
            return div();
        };
        let i = editor.button;
        let repeat = editor.draft.buttons[i][2];
        let repeats = editor.draft.macros[i].as_ref().map(|_| {
            let choice = self.choice(
                "repeat",
                mouse::REPEATS
                    .iter()
                    .map(|&(v, label)| (label.into(), v == repeat)),
                move |hub, n, _, _| {
                    if let Some(e) = &mut hub.mouse {
                        e.draft.buttons[i][2] = mouse::REPEATS[n].0;
                    }
                },
                cx,
            );
            crate::row("Повторять", choice)
        });
        div()
            .flex()
            .flex_col()
            .gap(px(14.))
            .child(title("Выбери кнопку, которая запускает макрос"))
            .child(self.button_cards(editor, cx))
            .children(self.macro_panel(mouse::MACRO_EVENTS, cx))
            .children(repeats)
    }

    pub fn keyboard_macros(&self, cx: &mut Context<Self>) -> Div {
        let p = self.glass.palette;
        let Some(editor) = &self.keyboard else {
            return div();
        };
        let Some(all) = editor.draft.macros() else {
            return div().child(title(
                "В клавиатуре макросы из другой программы, приложение их не меняет",
            ));
        };
        let id = editor.macro_id;
        let mut ids: Vec<u8> = all.iter().map(|m| m.0).collect();
        let free = (0..=u8::MAX).find(|i| !ids.contains(i)).unwrap_or(0);
        ids.push(free);
        let pills = ids.into_iter().map(|i| {
            let label = if i == free {
                "Новый".into()
            } else {
                format!("Макрос {}", u16::from(i) + 1)
            };
            // Удалённый макрос открыт как новый
            let on = i == id || (i == free && all.iter().all(|m| m.0 != id));
            self.button(
                ("macro", usize::from(i)),
                label,
                Look::Choice(on),
                !self.busy,
                cx,
                move |hub, _, cx| {
                    hub.edit_keyboard(cx, |e| {
                        e.macro_id = i;
                        Ok(())
                    })
                },
            )
            .when(!on, |d| d.bg(rgba(p.field)))
        });
        let uses: Vec<_> = editor
            .draft
            .macro_uses(id)
            .into_iter()
            .map(|(layer, slot)| {
                let with_fn = if layer == crate::keyboard::Layer::Fn {
                    "Fn + "
                } else {
                    ""
                };
                format!("{with_fn}{}", editor.draft.board.label(slot))
            })
            .collect();
        let hint = if uses.is_empty() {
            "Чтобы запускать макрос, выбери клавишу в «Назначениях» и раздел «Макросы»".into()
        } else {
            format!("Запускают: {}", uses.join(", "))
        };
        div()
            .flex()
            .flex_col()
            .gap(px(14.))
            .child(div().flex().flex_wrap().gap(px(8.)).children(pills))
            .children(self.macro_panel(editor.draft.macro_room(id), cx))
            .child(div().text_color(rgba(p.muted)).child(hint))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn recording_is_balanced_and_fits() {
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        let mut tape = Tape::new();
        assert!(tape.key(40, false, 6, at(0)), "Enter зажали до записи");
        assert!(tape.key(0xE0, true, 6, at(5)));
        assert!(tape.key(6, true, 6, at(105)));
        assert!(tape.key(6, true, 6, at(135)), "автоповтор");
        assert!(tape.key(6, false, 6, at(155)));
        assert!(tape.key(7, true, 6, at(70_155)));
        assert!(!tape.key(8, true, 6, at(70_160)), "места нет");
        let steps: Vec<_> = tape
            .finish(6, at(70_165))
            .iter()
            .map(|e| (e.input, e.press, e.pause))
            .collect();
        let (ctrl, c, d) = (Input::Key(0xE0), Input::Key(6), Input::Key(7));
        assert_eq!(
            steps,
            [
                (ctrl, true, 0),
                (c, true, 100),
                (c, false, 50),
                (d, true, u16::MAX),
                (d, false, 10),
                (ctrl, false, 0),
            ]
        );
    }
}
