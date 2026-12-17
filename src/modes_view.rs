//! Раздел «Режимы»: пары клавиш и особые режимы одной клавиши.

use crate::{
    Hub, Look, keyboard,
    keyboard::{Board, Depth, Layer, Memory, Mode, Modes, PAIR_DEEPER, Pair, Stage},
    keyboard_view::KeyboardEditor,
    title,
};
use gpui::{Context, Div, FontWeight, SharedString, div, prelude::*, px, rgba};

/// Какую клавишу режима сейчас выбирают.
#[derive(Clone, Copy, PartialEq)]
pub enum Field {
    Hold,
    Tap,
    Toggle,
    /// Номер действия по глубине.
    Output(usize),
}

/// Сколько держать, мс.
const HOLD_MS: [u16; 5] = [100, 150, 200, 300, 400];
const POINTS: [&str; 4] = ["Вниз", "Глубоко", "Вверх", "Возврат"];

type Add = fn(&mut Memory, u8) -> Result<(), String>;

/// Ставит клавишу в поле режима.
fn assign(memory: &mut Memory, slot: u8, field: Field, usage: u8) -> Result<(), String> {
    let Some((_, mode)) = memory.modes().into_iter().find(|m| m.0 == slot) else {
        return Ok(());
    };
    let mode = match (mode, field) {
        (Mode::HoldTap { tap, ms, .. }, Field::Hold) => Mode::HoldTap {
            hold: usage,
            tap,
            ms,
        },
        (Mode::HoldTap { hold, ms, .. }, Field::Tap) => Mode::HoldTap {
            hold,
            tap: usage,
            ms,
        },
        (Mode::Toggle(_), Field::Toggle) => Mode::Toggle(usage),
        (Mode::Depth(id), Field::Output(i)) => {
            let mut depth = memory.depth(id);
            depth.outputs[i].0 = usage;
            return memory.set_depth(id, depth);
        }
        _ => return Ok(()),
    };
    memory.set_mode(slot, mode)
}

impl Hub {
    /// Клавиша со схемы или из списка попадает в поле, которое ждёт выбора.
    pub fn pick_key(&mut self, usage: u8, cx: &mut Context<Self>) {
        self.edit_keyboard(cx, |e| match e.picking.take() {
            Some((slot, field)) => assign(&mut e.draft, slot, field, usage),
            None => Ok(()),
        });
    }

    pub fn modes_panel(&self, editor: &KeyboardEditor, cx: &mut Context<Self>) -> Div {
        let p = self.glass.palette;
        let pairs = editor.draft.pairs();
        let modes = editor.draft.modes();
        let board = editor.draft.board;
        let empty = pairs.is_empty() && modes.is_empty();
        let chosen = editor.selected.len();
        let link = self.button(
            "pair",
            "Связать две клавиши",
            Look::Plain,
            !self.busy && chosen == 2,
            cx,
            |hub, _, cx| {
                hub.edit_keyboard(cx, |e| {
                    let &[first, second] = &e.selected[..] else {
                        return Err("Выбери ровно две клавиши".into());
                    };
                    e.draft.add_pair(Pair {
                        first,
                        second,
                        mode: keyboard::PAIR_MODES[0].0,
                    })
                })
            },
        );
        let singles: [(&str, Modes, Add); 3] = [
            ("Касание и удержание", Modes::Keys, Memory::add_hold_tap),
            ("Переключатель", Modes::Keys, Memory::add_toggle),
            ("По глубине", Modes::All, Memory::add_depth),
        ];
        let singles = singles.into_iter().filter(|s| s.1 <= board.modes);
        let singles = singles.map(|(label, _, add)| {
            self.button(
                label,
                label,
                Look::Plain,
                !self.busy && chosen > 0,
                cx,
                move |hub, _, cx| {
                    hub.edit_keyboard(cx, |e| {
                        e.selected
                            .iter()
                            .try_for_each(|&slot| add(&mut e.draft, slot))
                    })
                },
            )
        });
        let add = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(8.))
            .child(link)
            .children(singles)
            .when(chosen == 0, |d| {
                d.child(
                    div()
                        .pl(px(6.))
                        .text_color(rgba(p.muted))
                        .child("Сначала выбери клавиши на схеме"),
                )
            });
        let mut cards: Vec<(bool, Div)> = Vec::new();
        for pair in pairs {
            let chosen = [pair.first, pair.second].map(|slot| editor.selected.contains(&slot));
            cards.push((chosen.contains(&true), self.pair_card(board, pair, cx)));
        }
        for (slot, mode) in modes {
            let chosen = editor.selected.contains(&slot);
            cards.push((chosen, self.mode_card(editor, slot, mode, cx)));
        }
        // Выделенные первыми: новый режим сразу на виду
        cards.sort_by_key(|card| !card.0);
        let intro = empty.then(|| {
            div()
                .flex()
                .flex_col()
                .gap(px(6.))
                .text_color(rgba(p.muted))
                .child("Связать две клавиши: что нажато, если зажать обе, например A и D.")
                .when(board.modes >= Modes::Keys, |d| {
                    d.child("Касание и удержание: коротко нажал, сработала одна клавиша, подержал, другая.")
                        .child("Переключатель: короткое нажатие зажимает клавишу до следующего нажатия.")
                })
                .when(board.modes >= Modes::All, |d| {
                    d.child("По глубине: до четырёх действий на одной клавише, смотря как глубоко нажал.")
                })
        });
        div()
            .flex()
            .flex_col()
            .gap(px(18.))
            .child(add)
            .children(intro)
            .children(cards.into_iter().map(|card| card.1))
    }

    fn pair_card(&self, board: &Board, pair: Pair, cx: &mut Context<Self>) -> Div {
        let p = self.glass.palette;
        let names = [pair.first, pair.second].map(|slot| board.label(slot));
        let id = usize::from(pair.first);
        let remove = self.button(
            ("unpair", id),
            "Убрать пару",
            Look::Plain,
            !self.busy,
            cx,
            move |hub, _, cx| {
                hub.edit_keyboard(cx, |e| {
                    e.draft.remove_pair(pair);
                    Ok(())
                })
            },
        );
        let modes = keyboard::PAIR_MODES.into_iter();
        let modes = modes.filter(|m| m.0 != PAIR_DEEPER || board.modes == Modes::All);
        let modes = modes.map(|(mode, label)| {
            let hint = match mode {
                1 => format!("{} всегда важнее", names[0]),
                2 => format!("{} всегда важнее", names[1]),
                3 => "Новая заменяет прежнюю".into(),
                PAIR_DEEPER => "Решает глубина нажатия".into(),
                _ => "Обе не работают".into(),
            };
            self.button(
                ("mode", id * 8 + usize::from(mode)),
                label,
                Look::Choice(mode == pair.mode),
                !self.busy,
                cx,
                move |hub, _, cx| {
                    hub.edit_keyboard(cx, |e| {
                        e.draft.remove_pair(pair);
                        e.draft.add_pair(Pair { mode, ..pair })
                    })
                },
            )
            .flex_1()
            .min_w_0()
            .h(px(64.))
            .flex_col()
            .items_start()
            .justify_center()
            .when(mode != pair.mode, |d| d.bg(rgba(p.field)))
            .when(mode == pair.mode, |d| d.border_color(rgba(p.ink)))
            .child(
                div()
                    .max_w_full()
                    .truncate()
                    .text_size(px(13.))
                    .font_weight(FontWeight::NORMAL)
                    .child(SharedString::from(hint)),
            )
        });
        div()
            .flex()
            .flex_col()
            .gap(px(10.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(14.))
                    .child(title(format!("{} + {}", names[0], names[1])))
                    .child(remove),
            )
            .child(div().flex().gap(px(8.)).children(modes))
    }

    fn mode_card(
        &self,
        editor: &KeyboardEditor,
        slot: u8,
        mode: Mode,
        cx: &mut Context<Self>,
    ) -> Div {
        let p = self.glass.palette;
        let board = editor.draft.board;
        let label = board.label(slot);
        let name = match mode {
            Mode::HoldTap { .. } => "касание и удержание",
            Mode::Toggle(_) => "переключатель",
            Mode::Depth(_) => "по глубине",
        };
        let remove = self.button(
            ("remove-mode", usize::from(slot)),
            "Убрать",
            Look::Plain,
            !self.busy,
            cx,
            move |hub, _, cx| {
                hub.edit_keyboard(cx, |e| {
                    e.picking = None;
                    e.draft.reset_key(Layer::Base, slot);
                    Ok(())
                })
            },
        );
        let word = |text| div().text_color(rgba(p.muted)).child(text);
        let line = || div().flex().flex_wrap().items_center().gap(px(10.));
        let body = match mode {
            Mode::HoldTap { hold, tap, ms } => {
                let mut times = HOLD_MS.to_vec();
                if !times.contains(&ms) {
                    times.push(ms);
                    times.sort();
                }
                let times = times.into_iter().map(|value| {
                    self.button(
                        ("hold-ms", usize::from(slot) * 10_000 + usize::from(value)),
                        value.to_string(),
                        Look::Choice(value == ms),
                        !self.busy,
                        cx,
                        move |hub, _, cx| {
                            let mode = Mode::HoldTap {
                                hold,
                                tap,
                                ms: value,
                            };
                            hub.edit_keyboard(cx, |e| e.draft.set_mode(slot, mode))
                        },
                    )
                    .px(px(14.))
                });
                let times = div()
                    .flex()
                    .p(px(3.))
                    .rounded(px(23.))
                    .bg(rgba(p.field))
                    .children(times);
                line()
                    .child(word("Коротко"))
                    .child(self.key_field(editor, slot, Field::Tap, tap, cx))
                    .child(word("Удержание"))
                    .child(self.key_field(editor, slot, Field::Hold, hold, cx))
                    .child(word("Дольше, мс"))
                    .child(times)
            }
            Mode::Toggle(usage) => line()
                .child(word("Зажимает"))
                .child(self.key_field(editor, slot, Field::Toggle, usage, cx))
                .child(word(
                    "до следующего короткого нажатия. Удержание работает как обычно",
                )),
            Mode::Depth(id) => self.depth_table(editor, slot, id, cx),
        };
        let picking = editor.picking.is_some_and(|s| s.0 == slot);
        // Чего нет на схеме, выбирается из списка
        let on_board = |usage| board.keys().any(|k| k.usage == usage);
        let others = picking.then(|| {
            let buttons = keyboard::macro_keys()
                .filter(|k| !on_board(k.1))
                .map(|(label, usage)| {
                    self.button(
                        SharedString::from(format!("pick-{label}")),
                        label,
                        Look::Plain,
                        true,
                        cx,
                        move |hub, _, cx| hub.pick_key(usage, cx),
                    )
                    .px(px(14.))
                })
                .collect::<Vec<_>>();
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(6.))
                .child(word("Нажми клавишу на схеме или выбери здесь"))
                .children(buttons)
        });
        div()
            .flex()
            .flex_col()
            .gap(px(10.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(14.))
                    .child(title(format!("{label}: {name}")))
                    .child(remove),
            )
            .child(body)
            .children(others)
    }

    /// Клавиша режима. После щелчка ждёт новую со схемы.
    fn key_field(
        &self,
        editor: &KeyboardEditor,
        slot: u8,
        field: Field,
        usage: u8,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let p = self.glass.palette;
        let on = editor.picking == Some((slot, field));
        let label = match usage {
            0 => "Не задано",
            _ => keyboard::key_name(usage).unwrap_or("?"),
        };
        let index = match field {
            Field::Hold => 0,
            Field::Tap => 1,
            Field::Toggle => 2,
            Field::Output(i) => 3 + i,
        };
        self.button(
            ("mode-key", usize::from(slot) * 8 + index),
            if on {
                "Какая клавиша?"
            } else {
                label
            },
            Look::Choice(on),
            !self.busy,
            cx,
            move |hub, _, cx| {
                hub.edit_keyboard(cx, |e| {
                    e.picking = (!on).then_some((slot, field));
                    Ok(())
                })
            },
        )
        .when(!on, |d| d.bg(rgba(p.field)))
        .when(on, |d| d.border_color(rgba(p.ink)))
    }

    /// Строки: действия, столбцы: точки хода.
    fn depth_table(
        &self,
        editor: &KeyboardEditor,
        slot: u8,
        id: u8,
        cx: &mut Context<Self>,
    ) -> Div {
        let p = self.glass.palette;
        let depth = editor.draft.depth(id);
        let edit = move |hub: &mut Hub, cx: &mut Context<Hub>, depth: Depth| {
            hub.edit_keyboard(cx, |e| e.draft.set_depth(id, depth))
        };
        let first = || div().flex_none().w(px(170.)).flex();
        let cell = || div().flex_1().min_w_0().flex().justify_center();
        let points = POINTS.iter().enumerate().map(|(i, name)| {
            let value = depth.points[i];
            let step = |sign: &'static str, to: Option<u8>, cx: &mut Context<Self>| {
                self.button(
                    (sign, usize::from(slot) * 4 + i),
                    sign,
                    Look::Plain,
                    !self.busy && to.is_some(),
                    cx,
                    move |hub, _, cx| {
                        let mut depth = depth;
                        depth.points[i] = to.unwrap_or(value);
                        edit(hub, cx, depth);
                    },
                )
                .aria_label(format!("{name}: {sign} 0,1 мм"))
                .size(px(32.))
                .px_0()
                .justify_center()
            };
            cell()
                .flex_col()
                .items_center()
                .gap(px(4.))
                .child(div().text_color(rgba(p.muted)).child(*name))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .child(step("−", value.checked_sub(1), cx))
                        .child(div().font_weight(FontWeight::SEMIBOLD).child(format!(
                            "{},{} мм",
                            value / 10,
                            value % 10
                        )))
                        .child(step("+", value.checked_add(1), cx)),
                )
        });
        let header = div()
            .flex()
            .items_end()
            .gap(px(8.))
            .child(first().text_color(rgba(p.muted)).child("Действие"))
            .children(points);
        let rows: Vec<_> = depth
            .outputs
            .iter()
            .enumerate()
            .map(|(output, &(usage, stages))| {
                let key = self.key_field(editor, slot, Field::Output(output), usage, cx);
                let stages = stages.into_iter().enumerate().map(|(point, stage)| {
                    let (label, next) = match stage {
                        Stage::Nothing => ("—", Stage::Tap),
                        Stage::Tap => ("Нажать", Stage::Hold),
                        Stage::Hold => ("Держать", Stage::Nothing),
                    };
                    let on = stage != Stage::Nothing;
                    let button = self
                        .button(
                            ("stage", (usize::from(slot) * 4 + output) * 4 + point),
                            label,
                            Look::Choice(on),
                            !self.busy && usage != 0,
                            cx,
                            move |hub, _, cx| {
                                let mut depth = depth;
                                depth.outputs[output].1[point] = next;
                                edit(hub, cx, depth);
                            },
                        )
                        .aria_label(format!("{}: {label}", POINTS[point]))
                        .w_full()
                        .justify_center()
                        .when(!on, |d| d.bg(rgba(p.field)));
                    cell().child(button)
                });
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(first().child(key))
                    .children(stages)
            })
            .collect();
        div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(header)
            .children(rows)
            .child(
                div()
                    .text_color(rgba(p.muted))
                    .child("«Нажать»: один раз в этой точке. «Держать»: до следующей точки."),
            )
    }
}
