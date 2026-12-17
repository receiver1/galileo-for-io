#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod devices;
mod glass;
mod keyboard;
mod keyboard_view;
mod macro_view;
mod macros;
mod modes_view;
mod mouse;
mod mouse_view;
mod slide;

use devices::Status;
use glass::{ACCENT, Glass, WHITE, shadow};
use gpui::{
    AnimationExt, App, AsyncWindowContext, Bounds, Context, Decorations, Div, ElementId,
    FontWeight, MouseButton, PathBuilder, PathPromptOptions, Role, SharedString, SpringAnimation,
    SpringConfig, Stateful, Subscription, Task, TitlebarOptions, Toggled, WeakEntity, Window,
    WindowBounds, WindowControlArea, WindowDecorations, WindowOptions, canvas, div, prelude::*, px,
    rgba, size,
};
use gpui_component::{Root, TitleBar, scroll::ScrollableElement};
use keyboard_view::KeyboardEditor;
use macro_view::MacroEditor;
use mouse_view::MouseEditor;
use slide::Slide;
use std::{
    cell::RefCell,
    collections::HashMap,
    path::{Path, PathBuf},
    time::Duration,
};

struct Hub {
    glass: Glass,
    /// `None` до первого чтения.
    status: Option<Status>,
    tab: Tab,
    /// Семейство, выбранное в доке, хотя подключено другое.
    absent: Option<&'static str>,
    /// Правки поверх прочитанных настроек. Живут, даже если устройство замолчало.
    mouse: Option<MouseEditor>,
    keyboard: Option<KeyboardEditor>,
    macros: MacroEditor,
    /// Выделения переключателей: устройство и имя.
    slides: RefCell<HashMap<(&'static str, &'static str), Slide>>,
    /// Итог последнего действия.
    message: Option<Result<&'static str, String>>,
    busy: bool,
    /// Подготовка фона.
    painting: Task<()>,
    _watch: Task<()>,
    _theme: Subscription,
}

#[derive(Clone, Copy, PartialEq)]
enum Tab {
    Mouse,
    Keyboard,
}

impl Tab {
    fn name(self) -> &'static str {
        match self {
            Tab::Mouse => "Мышь",
            Tab::Keyboard => "Клавиатура",
        }
    }

    /// Подпись семейства в доке и название каждой поддерживаемой модели.
    fn models(self) -> Vec<(&'static str, &'static str)> {
        match self {
            Tab::Mouse => mouse::MODELS.iter().map(|m| (m.short, m.name)).collect(),
            Tab::Keyboard => keyboard::BOARDS.iter().map(|b| (b.short, b.name)).collect(),
        }
    }

    /// Модели одного семейства в списках стоят подряд.
    fn families(self) -> Vec<&'static str> {
        let mut families: Vec<_> = self.models().into_iter().map(|m| m.0).collect();
        families.dedup();
        families
    }
}

const CLOSE: u32 = 0xd93a34ff;
/// Как часто проверять, что подключено.
const WATCH_EVERY: Duration = Duration::from_secs(2);
const PROFILE_SAVED: &str = "Профиль сохранён";

enum Write {
    Mouse(mouse::Settings),
    Keyboard {
        base: Box<keyboard::Memory>,
        wanted: Box<keyboard::Memory>,
    },
}

impl Write {
    fn tab(&self) -> Tab {
        match self {
            Write::Mouse(_) => Tab::Mouse,
            Write::Keyboard { .. } => Tab::Keyboard,
        }
    }

    fn model(&self) -> &'static str {
        match self {
            Write::Mouse(settings) => settings.model.id,
            Write::Keyboard { base, .. } => base.board.id,
        }
    }

    /// Блокирует поток, пока устройство не подтвердит запись.
    fn apply(self) -> Result<(), String> {
        let path =
            devices::backup_path(self.model()).ok_or("Не найдена папка для копии настроек")?;
        match self {
            Write::Mouse(settings) => devices::apply_mouse(&settings, &path),
            Write::Keyboard { base, wanted } => keyboard::apply(&base, &wanted, &path),
        }
    }
}

/// Вид кнопки.
#[derive(Clone, Copy, PartialEq)]
enum Look {
    /// Действие.
    Plain,
    /// Главное действие окна.
    Main,
    /// Один из вариантов, выбран или нет.
    Choice(bool),
    /// Вариант в капсуле: его выделение рисует `Slide`.
    Segment(bool),
}

/// Крестик линиями: буква «×» сидит в строке ниже середины.
fn cross() -> impl IntoElement {
    canvas(
        |_, _, _| (),
        |bounds, _, window, _| {
            let mut path = PathBuilder::stroke(px(1.2));
            path.move_to(bounds.origin);
            path.line_to(bounds.bottom_right());
            path.move_to(bounds.top_right());
            path.line_to(bounds.bottom_left());
            if let Ok(path) = path.build() {
                window.paint_path(path, window.text_style().color);
            }
        },
    )
    .size(px(9.))
}

/// Правки переживают перечитывание, если настройки в устройстве прежние или задан `keep`.
fn rebase<T: Clone + PartialEq>(base: &mut T, draft: &mut T, fresh: &T, keep: bool) {
    if !keep && fresh != base {
        *draft = fresh.clone();
    }
    *base = fresh.clone();
}

impl Hub {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let theme = cx.observe_window_appearance(window, |hub, window, cx| {
            hub.repaint(None, window, cx);
        });
        let mut hub = Self {
            glass: Glass::plain(Glass::sync_theme(window, cx)),
            painting: Task::ready(()),
            _watch: Task::ready(()),
            status: None,
            tab: Tab::Keyboard,
            absent: None,
            mouse: None,
            keyboard: None,
            macros: MacroEditor::new(window, cx),
            slides: RefCell::default(),
            message: None,
            busy: false,
            _theme: theme,
        };
        hub.run(None, window, cx);
        hub._watch = cx.spawn_in(window, async move |this, cx| {
            // Ошибка здесь значит, что окно закрыли
            Self::watch(this, cx).await.ok();
        });
        hub.repaint(None, window, cx);
        hub
    }

    /// Перерисовывает фон и стекло под текущую тему, сначала сохранив новую картинку.
    fn repaint(&mut self, picked: Option<PathBuf>, window: &mut Window, cx: &mut Context<Self>) {
        let palette = Glass::sync_theme(window, cx);
        self.glass.palette = palette;
        let work = cx.background_executor().spawn(async move {
            if let Some(picked) = picked {
                save_background(&picked)?;
            }
            // Без своей картинки остаётся сияние
            let photo = background_path().filter(|p| p.exists());
            let photo = photo.map(|p| glass::open_photo(&p)).transpose();
            let error = photo.as_ref().err().cloned();
            Ok((Glass::draw(photo.unwrap_or_default(), palette), error))
        });
        // Новая задача отменяет прежнюю: старый фон не ляжет поверх нового
        self.painting = cx.spawn_in(window, async move |this, cx| {
            let drawn: Result<_, String> = work.await;
            this.update_in(cx, |hub, window, cx| {
                let error = match drawn {
                    Ok((glass, error)) => {
                        std::mem::replace(&mut hub.glass, glass).release(window);
                        error
                    }
                    Err(e) => Some(e),
                };
                if let Some(e) = error {
                    hub.fail(e, cx);
                }
                cx.notify();
            })
            .ok();
        });
    }

    fn set_background(&mut self, path: &Path, window: &mut Window, cx: &mut Context<Self>) {
        self.message = None;
        self.repaint(Some(path.to_owned()), window, cx);
    }

    fn reset_background(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(Err(e)) = background_path().map(std::fs::remove_file) {
            return self.fail(format!("Не удалось убрать картинку: {e}"), cx);
        }
        self.repaint(None, window, cx);
    }

    /// Выполняет запись, если она передана, и заново читает устройства.
    fn run(&mut self, write: Option<Write>, window: &mut Window, cx: &mut Context<Self>) {
        self.busy = true;
        self.message = None;
        cx.notify();
        let target = write.as_ref().map(Write::tab);
        let work = cx.background_executor().spawn(async move {
            let _turn = devices::EXCHANGE.lock();
            let written = write.map(Write::apply);
            (written, devices::read_mouse(), devices::read_keyboard())
        });
        cx.spawn_in(window, async move |this, cx| {
            let (written, mouse, keyboard) = work.await;
            this.update_in(cx, |hub, window, cx| {
                let failed = |tab| target == Some(tab) && matches!(written, Some(Err(_)));
                hub.take_mouse(&mouse, failed(Tab::Mouse), window, cx);
                hub.take_keyboard(&keyboard, failed(Tab::Keyboard), window, cx);
                hub.status = Some(Status { mouse, keyboard });
                if let Some(written) = written {
                    hub.message = Some(written.map(|()| "Записано и проверено"));
                }
                hub.busy = false;
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn take_mouse(
        &mut self,
        mouse: &Result<mouse::Mouse, String>,
        keep: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Ok(m) = mouse else { return };
        match &mut self.mouse {
            // У другой модели свои границы и кнопки, правки ей не подходят
            Some(e) if e.draft.model == m.settings.model => e.refresh(m, keep, window, cx),
            _ => self.mouse = Some(MouseEditor::new(m, window, cx)),
        }
    }

    fn take_keyboard(
        &mut self,
        keyboard: &Result<keyboard::Keyboard, String>,
        keep: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Ok(k) = keyboard else { return };
        match &mut self.keyboard {
            Some(e) if e.draft.board == k.memory.board => e.refresh(&k.memory, keep, window, cx),
            _ => self.keyboard = Some(KeyboardEditor::new(&k.memory, window, cx)),
        }
    }

    /// Сам замечает подключение и отключение, а спящее устройство ждёт, пока проснётся.
    async fn watch(this: WeakEntity<Self>, cx: &mut AsyncWindowContext) -> gpui::Result<()> {
        let look = || async { devices::plugged() };
        let mut seen = cx.background_executor().spawn(look()).await;
        loop {
            cx.background_executor().timer(WATCH_EVERY).await;
            let now = cx.background_executor().spawn(look()).await;
            let changed = now != seen;
            let wanted = this.update(cx, |hub, _| {
                let status = hub.status.as_ref().filter(|_| !hub.busy)?;
                let again = [status.mouse.as_ref().err(), status.keyboard.as_ref().err()]
                    .map(|e| changed || e.is_some_and(|e| e != devices::ABSENT));
                again.contains(&true).then_some(again)
            })?;
            let Some([mouse, keyboard]) = wanted else {
                // Изменение, которое пришлось на запись, дождётся следующего раза
                continue;
            };
            let read = async move {
                let _turn = devices::EXCHANGE.lock();
                (
                    mouse.then(devices::read_mouse),
                    keyboard.then(devices::read_keyboard),
                )
            };
            let (mouse, keyboard) = cx.background_executor().spawn(read).await;
            let taken = this.update_in(cx, |hub, window, cx| {
                // Пока читали, началась запись: она сама перечитает свежее
                let Some(mut status) = hub.status.take_if(|_| !hub.busy) else {
                    return false;
                };
                if let Some(mouse) = mouse {
                    hub.take_mouse(&mouse, hub.dirty(Tab::Mouse), window, cx);
                    status.mouse = mouse;
                }
                if let Some(keyboard) = keyboard {
                    hub.take_keyboard(&keyboard, hub.dirty(Tab::Keyboard), window, cx);
                    status.keyboard = keyboard;
                }
                hub.status = Some(status);
                cx.notify();
                true
            })?;
            if taken {
                seen = now;
            }
        }
    }

    fn fail(&mut self, error: String, cx: &mut Context<Self>) {
        self.message = Some(Err(error));
        cx.notify();
    }

    /// Метка модели и подпись в доке. `None`, пока устройство не прочитано.
    fn model(&self, tab: Tab) -> Option<(&'static str, &'static str)> {
        match tab {
            Tab::Mouse => self.mouse.as_ref().map(|e| {
                let model = e.draft.model;
                (model.id, model.short)
            }),
            Tab::Keyboard => self.keyboard.as_ref().map(|e| {
                let board = e.draft.board;
                (board.id, board.short)
            }),
        }
    }

    fn dirty(&self, tab: Tab) -> bool {
        match tab {
            Tab::Mouse => self.mouse.as_ref().is_some_and(MouseEditor::dirty),
            Tab::Keyboard => self.keyboard.as_ref().is_some_and(KeyboardEditor::dirty),
        }
    }

    fn write(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.tab {
            Tab::Mouse => match self.mouse.as_ref().map(MouseEditor::settings) {
                Some(Ok(settings)) => self.run(Some(Write::Mouse(settings)), window, cx),
                Some(Err(e)) => self.fail(e, cx),
                None => {}
            },
            Tab::Keyboard => self.write_keyboard(None, window, cx),
        }
    }

    fn undo(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.tab {
            Tab::Mouse => self.mouse.iter_mut().for_each(|e| e.undo(window, cx)),
            Tab::Keyboard => self.keyboard.iter_mut().for_each(|e| e.undo(window, cx)),
        }
        self.message = None;
        cx.notify();
    }

    fn restore(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(path) = self.backup_path() else {
            return;
        };
        match self.tab {
            Tab::Mouse => {
                let Some(editor) = &self.mouse else { return };
                match mouse::load_backup(editor.draft.model, &path) {
                    Ok(settings) => self.run(Some(Write::Mouse(settings)), window, cx),
                    Err(e) => self.fail(e, cx),
                }
            }
            Tab::Keyboard => self.restore_keyboard(&path, window, cx),
        }
    }

    fn backup_path(&self) -> Option<PathBuf> {
        devices::backup_path(self.model(self.tab)?.0)
    }

    /// Сохраняет то, что на экране, вместе с незаписанными правками.
    fn save_profile(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let tab = self.tab;
        let Some((id, short)) = self.model(tab) else {
            return;
        };
        let bytes = match tab {
            Tab::Mouse => self
                .mouse
                .as_ref()
                .map(|e| e.settings().map(|s| s.to_bytes())),
            Tab::Keyboard => self.keyboard.as_ref().map(|e| Ok(e.draft.to_backup())),
        };
        let bytes = match bytes {
            Some(Ok(bytes)) => bytes,
            Some(Err(e)) => return self.fail(e, cx),
            None => return,
        };
        let dir = std::env::home_dir().unwrap_or_default();
        let name = format!("{short}.galileo");
        let picked = cx.prompt_for_new_path(&dir, Some(&name));
        cx.spawn_in(window, async move |this, cx| {
            let Ok(picked) = picked.await else { return };
            let saved = match picked {
                Ok(None) => return,
                Ok(Some(path)) => devices::save_profile(&path, id, &bytes),
                Err(e) => Err(format!("Не удалось открыть выбор файла: {e}")),
            };
            this.update(cx, |hub, cx| {
                hub.message = Some(saved.map(|()| PROFILE_SAVED));
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Спрашивает файл и передаёт его дальше, если выбор не отменили.
    fn pick_file(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
        picked: impl FnOnce(&mut Hub, &Path, &mut Window, &mut Context<Hub>) + 'static,
    ) {
        let paths = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: None,
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(paths) = paths.await else { return };
            this.update_in(cx, |hub, window, cx| match paths {
                Ok(paths) => {
                    if let Some(path) = paths.iter().flatten().next() {
                        picked(hub, path, window, cx);
                    }
                }
                Err(e) => hub.fail(format!("Не удалось открыть выбор файла: {e}"), cx),
            })
            .ok();
        })
        .detach();
    }

    /// Показывает профиль из файла. В устройство он попадёт по кнопке «Записать».
    fn load_profile(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let tab = self.tab;
        self.pick_file(window, cx, move |hub, path, window, cx| {
            let Some((id, _)) = hub.model(tab) else {
                return;
            };
            let loaded = devices::load_profile(path, id).and_then(|bytes| match tab {
                Tab::Mouse => hub
                    .mouse
                    .as_mut()
                    .map_or(Ok(()), |e| e.load(&bytes, window, cx)),
                Tab::Keyboard => hub
                    .keyboard
                    .as_mut()
                    .map_or(Ok(()), |e| e.load(&bytes, window, cx)),
            });
            hub.message = Some(loaded.map(|()| "Профиль совпадает с тем, что в устройстве"));
            cx.notify();
        });
    }

    /// Кнопка-капсула. Выключенная не нажимается и бледнеет.
    fn button(
        &self,
        id: impl Into<ElementId>,
        label: impl Into<SharedString>,
        look: Look,
        enabled: bool,
        cx: &mut Context<Self>,
        click: impl Fn(&mut Hub, &mut Window, &mut Context<Hub>) + 'static,
    ) -> Stateful<Div> {
        let p = self.glass.palette;
        let label = label.into();
        let fill = match look {
            Look::Plain => Some(p.field),
            Look::Main => Some(ACCENT),
            Look::Choice(true) => Some(p.thumb),
            Look::Choice(false) | Look::Segment(_) => None,
        };
        div()
            .id(id)
            .role(Role::Button)
            .aria_label(label.clone())
            .when_some(
                match look {
                    Look::Choice(on) | Look::Segment(on) => Some(Toggled::from(on)),
                    _ => None,
                },
                |d, on| d.aria_toggled(on),
            )
            .flex_none()
            .h(px(40.))
            .px(px(18.))
            .flex()
            .items_center()
            .rounded(px(20.))
            // Место под рамку фокуса занято всегда, чтобы кнопка не прыгала
            .border_2()
            .border_color(rgba(0))
            .font_weight(FontWeight::SEMIBOLD)
            .when_some(fill, |d, fill| d.bg(rgba(fill)))
            .when(look == Look::Main, |d| d.text_color(rgba(WHITE)))
            .child(label)
            .map(|d| {
                if enabled {
                    d.focusable()
                        .tab_index(0)
                        .focus_visible(|s| s.border_color(rgba(p.ink)))
                        .cursor_pointer()
                        .on_click(cx.listener(move |hub, _, window, cx| {
                            click(hub, window, cx);
                            cx.notify();
                        }))
                } else {
                    d.opacity(0.45)
                }
            })
    }

    fn slide(&self, device: &'static str, name: &'static str) -> Slide {
        let mut slides = self.slides.borrow_mut();
        slides.entry((device, name)).or_default().clone()
    }

    /// Разделы страницы на отдельной стеклянной капсуле.
    fn tabs(
        &self,
        options: impl IntoIterator<Item = (&'static str, bool)>,
        pick: impl Fn(&mut Hub, usize, &mut Context<Hub>) + Clone + 'static,
        cx: &mut Context<Self>,
    ) -> Div {
        let slide = self.slide(self.tab.name(), "tabs");
        let buttons: Vec<_> = options
            .into_iter()
            .enumerate()
            .map(|(i, (label, on))| {
                let pick = pick.clone();
                self.button(
                    label,
                    label,
                    Look::Segment(on),
                    true,
                    cx,
                    move |hub, _, cx| pick(hub, i, cx),
                )
                .relative()
                .when(on, |d| d.child(slide.mark()))
            })
            .collect();
        self.glass
            .panel(25.)
            .flex_none()
            .flex()
            .gap(px(2.))
            .p(px(5.))
            .child(slide.drop(self.glass.palette.thumb, 20.))
            .children(buttons)
    }

    fn switch(
        &self,
        label: &'static str,
        on: bool,
        cx: &mut Context<Self>,
        click: impl Fn(&mut Hub, &mut Window, &mut Context<Hub>) + 'static,
    ) -> Stateful<Div> {
        let p = self.glass.palette;
        div()
            .id(label)
            .role(Role::Switch)
            .aria_label(label)
            .aria_toggled(Toggled::from(on))
            .flex_none()
            .w(px(68.))
            .h(px(32.))
            .p(px(3.))
            .rounded(px(16.))
            .border_2()
            .border_color(rgba(0))
            .bg(rgba(if on { glass::GREEN } else { p.switch_off }))
            .flex()
            .child(
                div()
                    .w(px(36.))
                    .h(px(22.))
                    .rounded(px(11.))
                    .bg(rgba(WHITE))
                    .shadow(vec![shadow(1., 4., 0., 0x00000059)])
                    .with_spring(
                        "knob",
                        SpringAnimation::new(SpringConfig::new(500., 36., 1.)).to(if on {
                            1.
                        } else {
                            0.
                        }),
                        |knob, at: f32| knob.ml(px(22. * at)),
                    ),
            )
            .when(!self.busy, |d| {
                d.focusable()
                    .tab_index(0)
                    .focus_visible(|s| s.border_color(rgba(p.ink)))
                    .cursor_pointer()
                    .on_click(cx.listener(move |hub, _, window, cx| {
                        click(hub, window, cx);
                        cx.notify();
                    }))
            })
    }

    /// Варианты в одной капсуле, выбран один.
    fn choice(
        &self,
        id: &'static str,
        options: impl Iterator<Item = (SharedString, bool)>,
        pick: impl Fn(&mut Hub, usize, &mut Window, &mut Context<Hub>) + Clone + 'static,
        cx: &mut Context<Self>,
    ) -> Div {
        let slide = self.slide(self.tab.name(), id);
        let buttons: Vec<_> = options
            .enumerate()
            .map(|(i, (label, on))| {
                let pick = pick.clone();
                self.button(
                    (id, i),
                    label,
                    Look::Segment(on),
                    !self.busy,
                    cx,
                    move |hub, window, cx| pick(hub, i, window, cx),
                )
                .opacity(1.)
                .relative()
                .when(on, |d| d.child(slide.mark()))
            })
            .collect();
        div()
            .relative()
            .flex()
            .flex_none()
            .p(px(3.))
            .rounded(px(23.))
            .bg(rgba(self.glass.palette.field))
            .child(slide.drop(self.glass.palette.thumb, 20.))
            .children(buttons)
    }

    /// Строки, которые есть у любого устройства.
    fn service_rows(&self, cx: &mut Context<Self>) -> Vec<Div> {
        let has_backup = self.backup_path().is_some_and(|p| p.exists());
        let restore = self.button(
            "restore",
            "Вернуть и записать",
            Look::Plain,
            !self.busy && has_backup,
            cx,
            Self::restore,
        );
        let refresh = self.refresh_button(cx);
        let save = self.button(
            "save-profile",
            "Сохранить в файл",
            Look::Plain,
            !self.busy,
            cx,
            Self::save_profile,
        );
        let load = self.button(
            "load-profile",
            "Загрузить из файла",
            Look::Plain,
            !self.busy,
            cx,
            Self::load_profile,
        );
        let profile = div().flex().gap(px(8.)).child(save).child(load);
        let picture = self.button(
            "background",
            "Выбрать картинку",
            Look::Plain,
            true,
            cx,
            |hub, window, cx| hub.pick_file(window, cx, Hub::set_background),
        );
        let aurora = self.button(
            "aurora-background",
            "Вернуть сияние",
            Look::Plain,
            self.glass.has_photo,
            cx,
            Self::reset_background,
        );
        let background = div().flex().gap(px(8.)).child(picture).child(aurora);
        let hint = |text| div().text_color(rgba(self.glass.palette.muted)).child(text);
        vec![
            row("Профиль", profile).child(hint("Все настройки этого устройства")),
            row("Исходные", restore).child(hint("Настройки до первой записи из этого приложения")),
            row("Устройство", refresh).child(hint("Если настройки менялись другой программой")),
            row("Фон окна", background).child(hint("PNG, JPEG или WebP, в устройство не пишется")),
        ]
    }

    fn refresh_button(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        self.button(
            "refresh",
            "Перечитать",
            Look::Plain,
            !self.busy,
            cx,
            |hub, window, cx| hub.run(None, window, cx),
        )
    }

    /// Своя рамка: за полосу окно двигают, справа его кнопки.
    fn title_bar(&self, window: &Window) -> TitleBar {
        let p = self.glass.palette;
        let maximized = window.is_maximized();
        let line = |w: f32, h: f32| div().w(px(w)).h(px(h)).bg(rgba(p.ink));
        let frame = |size: f32| {
            div()
                .size(px(size))
                .rounded(px(2.))
                .border_1()
                .border_color(rgba(p.ink))
        };
        let buttons = [
            (
                "Свернуть",
                WindowControlArea::Min,
                div().child(line(10., 1.)),
            ),
            (
                if maximized {
                    "Вернуть размер"
                } else {
                    "Развернуть"
                },
                WindowControlArea::Max,
                if maximized {
                    div()
                        .relative()
                        .size(px(11.))
                        .child(frame(8.).absolute().top_0().right_0())
                        .child(frame(8.).absolute().bottom_0().left_0())
                } else {
                    frame(10.)
                },
            ),
            ("Закрыть", WindowControlArea::Close, div().child(cross())),
        ];
        let buttons = buttons.map(|(label, area, icon)| {
            let close = area == WindowControlArea::Close;
            div()
                .id(label)
                .role(Role::Button)
                .aria_label(label)
                // Иначе нажатие досталось бы полосе под кнопкой, за которую двигают окно
                .occlude()
                .w(px(40.))
                .h(px(26.))
                .rounded(px(13.))
                .flex()
                .items_center()
                .justify_center()
                .hover(|s| {
                    if close {
                        s.bg(rgba(CLOSE)).text_color(rgba(WHITE))
                    } else {
                        s.bg(rgba(p.thumb))
                    }
                })
                .map(|d| {
                    if cfg!(windows) {
                        // Нажатие обработает сама Windows, вместе с выбором раскладки окон
                        d.window_control_area(area)
                    } else {
                        d.on_mouse_down(MouseButton::Left, |_, window, cx| {
                            window.prevent_default();
                            cx.stop_propagation();
                        })
                        .on_click(move |_, window, _| match area {
                            WindowControlArea::Min => window.minimize_window(),
                            WindowControlArea::Max => window.zoom_window(),
                            _ => window.remove_window(),
                        })
                    }
                })
                .child(icon)
        });
        // Если рамку всё же рисует сам Linux, вторые кнопки не нужны
        let ours =
            cfg!(windows) || matches!(window.window_decorations(), Decorations::Client { .. });
        TitleBar::new()
            .window_controls(false)
            .bg(rgba(0))
            .border_color(rgba(0))
            .text_color(rgba(p.ink))
            .pl(px(26.))
            .pr(px(8.))
            .child(
                div()
                    .text_size(px(13.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("Galileo for IO"),
            )
            .when(ours, |bar| {
                bar.child(div().flex().gap(px(2.)).children(buttons))
            })
    }

    fn header(&self, name: String, note: String, cx: &mut Context<Self>) -> Div {
        let muted = rgba(self.glass.palette.muted);
        div()
            .flex_none()
            .h(px(52.))
            .px(px(6.))
            .flex()
            .items_center()
            .justify_between()
            .gap(px(14.))
            .child(
                div()
                    .min_w_0()
                    .flex()
                    .items_baseline()
                    .gap(px(14.))
                    .child(
                        div()
                            .flex_none()
                            .text_size(px(30.))
                            .font_weight(FontWeight::BOLD)
                            .child(SharedString::from(name)),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_color(muted)
                            .child(SharedString::from(note)),
                    ),
            )
            .when(self.ready(), |d| {
                d.children(match self.tab {
                    Tab::Mouse => self.mouse.as_ref().map(|e| self.mouse_sections(e, cx)),
                    Tab::Keyboard => self.keyboard.as_ref().map(|e| self.sections(e, cx)),
                })
            })
    }

    fn online(&self, tab: Tab) -> bool {
        self.status.as_ref().is_some_and(|s| match tab {
            Tab::Mouse => s.mouse.is_ok(),
            Tab::Keyboard => s.keyboard.is_ok(),
        })
    }

    /// Выбранное семейство, если последним прочитано не оно.
    fn missing(&self) -> Option<&'static str> {
        let known = self.model(self.tab).map(|m| m.1);
        self.absent.filter(|&family| known != Some(family))
    }

    /// На экране устройство, которое на связи и прочитано.
    fn ready(&self) -> bool {
        self.missing().is_none() && self.online(self.tab)
    }

    fn dock(&self, cx: &mut Context<Self>) -> Div {
        let p = self.glass.palette;
        let slide = self.slide("", "dock");
        let shown = self.missing().or(self.model(self.tab).map(|m| m.1));
        let families = [Tab::Mouse, Tab::Keyboard]
            .into_iter()
            .flat_map(|tab| tab.families().into_iter().map(move |short| (tab, short)));
        let items = families.map(|(tab, short)| {
            let (w, h, radius) = match tab {
                Tab::Mouse => (16., 24., 8.),
                Tab::Keyboard => (26., 16., 4.),
            };
            let mark = match tab {
                Tab::Mouse => div().w(px(2.)).h(px(6.)).mt(px(3.)),
                Tab::Keyboard => div().w(px(12.)).h(px(2.)).mt(px(8.)),
            };
            let icon = div()
                .w(px(w))
                .h(px(h))
                .rounded(px(radius))
                .border_2()
                .border_color(rgba(p.ink))
                .flex()
                .justify_center()
                .child(mark.bg(rgba(p.ink)));
            let known = self.model(tab).is_some_and(|m| m.1 == short);
            let online = known && self.online(tab);
            let dirty = known && self.dirty(tab);
            let on = tab == self.tab && shown == Some(short);
            let name = format!(
                "{short}{}{}",
                if online {
                    ""
                } else {
                    ", не подключено"
                },
                if dirty {
                    ", есть незаписанные правки"
                } else {
                    ""
                }
            );
            let faded = if online { 1. } else { 0.5 };
            div()
                .id(short)
                .role(Role::Button)
                .aria_label(name)
                .aria_toggled(Toggled::from(on))
                .focusable()
                .tab_index(0)
                .relative()
                .w(px(72.))
                .h(px(60.))
                // Отделяет клавиатуры от мышей
                .when(Tab::Keyboard.families().first() == Some(&short), |d| {
                    d.ml(px(10.))
                })
                .rounded(px(30.))
                .border_2()
                .border_color(rgba(0))
                .focus_visible(|s| s.border_color(rgba(p.ink)))
                .cursor_pointer()
                .when(on, |d| d.child(slide.mark()))
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .child(
                    div()
                        .h(px(26.))
                        .flex()
                        .items_center()
                        .opacity(faded)
                        .child(icon),
                )
                .child(
                    div()
                        .text_size(px(13.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .opacity(faded)
                        .child(short),
                )
                .when(dirty, |d| {
                    d.child(
                        div()
                            .absolute()
                            .top(px(5.))
                            .right(px(12.))
                            .size(px(10.))
                            .rounded(px(5.))
                            .bg(rgba(0xff9a3dff)),
                    )
                })
                .on_click(cx.listener(move |hub, _, _, cx| {
                    let absent = (!known).then_some(short);
                    if (hub.tab, hub.absent) != (tab, absent) {
                        (hub.tab, hub.absent) = (tab, absent);
                        hub.message = None;
                        cx.notify();
                    }
                }))
        });
        self.glass
            .panel(36.)
            .flex_none()
            .p(px(5.))
            .flex()
            .gap(px(2.))
            .child(slide.drop(p.thumb, 30.))
            .children(items)
    }

    fn footer(&self, cx: &mut Context<Self>) -> Div {
        let p = self.glass.palette;
        let dirty = self.dirty(self.tab) && self.ready();
        let (text, color): (SharedString, u32) = match &self.message {
            _ if self.busy => ("Обмен с устройствами…".into(), p.muted),
            Some(Err(e)) => (e.clone().into(), p.error),
            Some(Ok(text)) if *text == PROFILE_SAVED => ((*text).into(), p.ink),
            _ if dirty => ("Есть незаписанные правки".into(), p.warn),
            Some(Ok(text)) => ((*text).into(), p.ink),
            None if self.ready() => ("Всё записано".into(), p.muted),
            None => ("".into(), p.muted),
        };
        // Равные бока держат док по центру
        let side = || div().flex_1().min_w_0().flex().items_center();
        let undo = self.button("undo", "Отменить", Look::Plain, !self.busy, cx, Self::undo);
        let write = self
            .button("write", "Записать", Look::Main, !self.busy, cx, Self::write)
            .shadow(vec![shadow(1., 1., 0., 0xffffff8c).inset()]);
        div()
            .flex_none()
            .flex()
            .items_center()
            .gap(px(12.))
            .child(
                side()
                    .pl(px(6.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgba(color))
                    .child(div().min_w_0().child(text)),
            )
            .child(self.dock(cx))
            .child(
                side()
                    .justify_end()
                    .gap(px(10.))
                    .when(dirty, |d| d.child(undo).child(write)),
            )
    }
}

fn title(text: impl Into<SharedString>) -> Div {
    div()
        .text_size(px(18.))
        .font_weight(FontWeight::SEMIBOLD)
        .child(text.into())
}

fn row(label: &'static str, control: impl IntoElement) -> Div {
    div()
        .flex()
        .items_center()
        .gap(px(14.))
        .child(
            div()
                .flex_none()
                .w(px(130.))
                .font_weight(FontWeight::SEMIBOLD)
                .child(label),
        )
        .child(control)
}

/// Содержимое панели, которое прокручивается, если не влезло.
fn scrolling(content: Div) -> impl IntoElement {
    content
        .id("scroll")
        .size_full()
        .px(px(24.))
        .py(px(18.))
        .overflow_y_scrollbar()
}

fn background_path() -> Option<PathBuf> {
    Some(devices::data_dir()?.join("background"))
}

/// Хранит копию картинки у себя: исходный файл могут удалить.
fn save_background(path: &Path) -> Result<(), String> {
    glass::open_photo(path)?;
    let bytes = std::fs::read(path).map_err(|e| format!("Картинка не читается: {e}"))?;
    let copy = background_path().ok_or("Не найдена папка для картинки")?;
    devices::save_backup(&copy, &bytes)
}

impl Render for Hub {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let fallback = match self.tab {
            Tab::Mouse => self.mouse.as_ref().map(|e| e.draft.model.name),
            Tab::Keyboard => self.keyboard.as_ref().map(|e| e.draft.board.name),
        }
        .unwrap_or(self.tab.name());
        let device = self.status.as_ref().map(|status| match self.tab {
            Tab::Mouse => status.mouse.as_ref().map(|m| {
                let b = &m.battery;
                let charging = if b.charging {
                    ", заряжается"
                } else {
                    ""
                };
                let note = format!("Заряд {}%{charging} · {} мВ", b.percent, b.millivolts);
                (m.settings.model.name.to_owned(), note)
            }),
            Tab::Keyboard => status
                .keyboard
                .as_ref()
                .map(|k| (k.memory.board.name.to_owned(), format!("v{}", k.firmware))),
        });
        let missing = self.missing();
        let (name, note, error) = match device {
            Some(device) if let Some(family) = missing => {
                // Иначе ошибка про «спит» или «Vial» потерялась бы
                let error = device.err().cloned();
                let error = error.unwrap_or("Не подключено".into());
                (family.to_owned(), String::new(), Some(error))
            }
            None => (fallback.into(), "Читаю…".into(), None),
            Some(Ok((name, note))) => (name, note, None),
            Some(Err(e)) => (fallback.into(), String::new(), Some(e.clone())),
        };
        let body = match (error, self.tab) {
            (Some(e), _) => {
                let family = missing.or(self.model(self.tab).map(|m| m.1));
                let photo = family.and_then(mouse_view::photo);
                let panel = self
                    .glass
                    .panel(28.)
                    .p(px(24.))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(20.))
                    .child(
                        div()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(px(6.))
                            .child(title(e))
                            .children(missing.map(|family| {
                                let models = self.tab.models().into_iter();
                                let names: Vec<_> =
                                    models.filter(|m| m.0 == family).map(|m| m.1).collect();
                                div()
                                    .text_color(rgba(self.glass.palette.muted))
                                    .child(format!("Поддерживаются: {}", names.join(", ")))
                            })),
                    )
                    .child(self.refresh_button(cx));
                div().child(
                    div()
                        .flex()
                        .items_start()
                        .gap(px(24.))
                        .children(photo.map(|p| p.column(None::<Div>)))
                        .child(panel.flex_1().min_w_0()),
                )
            }
            _ if !self.ready() => div(),
            (None, Tab::Mouse) => {
                div().children(self.mouse.as_ref().map(|e| self.mouse_page(e, cx)))
            }
            (None, Tab::Keyboard) => {
                div().children(self.keyboard.as_ref().map(|e| self.keyboard_page(e, cx)))
            }
        };
        div()
            .id("hub")
            // Блик на стекле идёт за мышкой и гаснет, когда она ушла
            .on_mouse_move(cx.listener(|_, _, _, cx| cx.notify()))
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .text_size(px(15.))
            .text_color(rgba(self.glass.palette.ink))
            .child(self.glass.wallpaper())
            .child(self.title_bar(window))
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .max_w(px(1400.))
                    .mx_auto()
                    .px(px(20.))
                    .pt(px(4.))
                    .pb(px(14.))
                    .flex()
                    .flex_col()
                    .gap(px(14.))
                    .child(self.header(name, note, cx))
                    .child(body.flex_1().min_h_0().flex().flex_col().gap(px(14.)))
                    .child(self.footer(cx)),
            )
    }
}

fn main() {
    gpui_platform::application().run(|cx: &mut App| {
        gpui_component::init(cx);
        cx.on_window_closed(|cx, _| {
            if cx.windows().is_empty() {
                cx.quit();
            }
        })
        .detach();

        let mut wanted = size(px(1240.), px(922.));
        if let Some(display) = cx.primary_display() {
            let screen = display.bounds().size;
            wanted = size(
                wanted.width.min(screen.width * 0.95),
                wanted.height.min(screen.height * 0.9),
            );
        }
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds::centered(None, wanted, cx))),
            window_min_size: Some(size(px(1140.), px(680.))),
            titlebar: Some(TitlebarOptions {
                title: Some("Galileo for IO".into()),
                ..TitleBar::title_bar_options()
            }),
            window_decorations: Some(WindowDecorations::Client),
            ..TitleBar::window_options()
        };
        let opening = cx.open_window(options, |window, cx| {
            let hub = cx.new(|cx| Hub::new(window, cx));
            cx.new(|cx| Root::new(hub, window, cx))
        });
        cx.spawn(async move |cx| {
            if let Err(e) = opening.await {
                eprintln!("Не удалось открыть окно: {e:#}");
                cx.update(|cx| cx.quit());
            }
        })
        .detach();
        cx.activate(true);
    });
}

#[cfg(test)]
mod tests {
    use super::{Tab, rebase};

    #[test]
    fn dock_shows_every_family_once() {
        let mice = ["Aurora", "Ergo", "Nova"];
        assert_eq!(Tab::Mouse.families(), mice);
        let boards = ["Type 68", "Type 84", "Type 105", "Typex"];
        assert_eq!(Tab::Keyboard.families(), boards);
    }

    #[test]
    fn edits_survive_unrelated_reads_and_failed_writes() {
        let after = |fresh: i32, failed| {
            let (mut base, mut draft) = (1, 2);
            rebase(&mut base, &mut draft, &fresh, failed);
            (base, draft)
        };
        assert_eq!(after(1, false), (1, 2), "записали другое устройство");
        assert_eq!(after(2, false), (2, 2), "правки записаны");
        assert_eq!(after(3, false), (3, 3), "настройки сменились снаружи");
        assert_eq!(after(3, true), (3, 2), "запись сорвалась на полпути");
    }
}
