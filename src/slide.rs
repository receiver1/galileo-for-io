//! Выделение, которое перетекает к выбранному варианту, как капля.

use gpui::{
    Bounds, IntoElement, Pixels, SpringConfig, SpringState, canvas, fill, point, prelude::*, px,
    rgba,
};
use std::{cell::RefCell, rc::Rc, time::Instant};

/// Край, летящий впереди, без отскока: иначе капля вылезет из капсулы.
const LEAD: SpringConfig = SpringConfig::new(600., 49., 1.);
/// Край, который её догоняет.
const TRAIL: SpringConfig = SpringConfig::new(190., 22.5, 1.);

#[derive(Default)]
struct State {
    /// Место выбранного варианта в этом кадре.
    seen: Option<Bounds<Pixels>>,
    /// Левый, верхний, правый и нижний край внутри капсулы.
    edges: [SpringState; 4],
    goal: Option<[f32; 4]>,
    /// Какие края летят впереди.
    leads: [bool; 4],
    last: Option<Instant>,
}

impl State {
    /// Двигает края на `dt` секунд. Отвечает, едут ли они ещё.
    fn advance(&mut self, goal: [f32; 4], dt: f32) -> bool {
        let Some(old) = self.goal.replace(goal) else {
            self.edges = goal.map(|position| SpringState {
                position,
                velocity: 0.,
            });
            return false;
        };
        if old != goal {
            self.leads = std::array::from_fn(|i| (goal[i] > self.edges[i].position) == (i >= 2));
        }
        let mut moving = false;
        for i in 0..4 {
            let spring = if self.leads[i] { LEAD } else { TRAIL };
            self.edges[i] = spring.step(self.edges[i], goal[i], dt);
            moving |= !spring.is_settled(self.edges[i], goal[i], 0.2);
        }
        if !moving {
            self.edges = goal.map(|position| SpringState {
                position,
                velocity: 0.,
            });
        }
        moving
    }
}

#[derive(Clone, Default)]
pub struct Slide(Rc<RefCell<State>>);

impl Slide {
    /// Вкладывается в выбранный вариант и запоминает его место.
    pub fn mark(&self) -> impl IntoElement + use<> {
        let state = self.0.clone();
        canvas(
            move |bounds, _, _| state.borrow_mut().seen = Some(bounds),
            |_, _, _, _| (),
        )
        .absolute()
        // Поверх прозрачной рамки фокуса
        .inset(px(-2.))
    }

    /// Сама капля. Кладётся в капсулу первой, под подписи.
    pub fn drop(&self, color: u32, radius: f32) -> impl IntoElement + use<> {
        let state = self.0.clone();
        canvas(
            |_, _, _| (),
            move |capsule, _, window, cx| {
                let mut state = state.borrow_mut();
                let Some(seen) = state.seen.take() else {
                    return;
                };
                let from = seen.origin - capsule.origin;
                let goal = [
                    from.x,
                    from.y,
                    from.x + seen.size.width,
                    from.y + seen.size.height,
                ]
                .map(f32::from);
                let now = Instant::now();
                // После покоя отсчёт начинается заново
                let dt = state.last.map_or(0., |t| (now - t).as_secs_f32().min(0.05));
                if cx.reduce_motion() {
                    state.goal = None;
                }
                let moving = state.advance(goal, dt);
                state.last = moving.then_some(now);
                if moving {
                    window.request_animation_frame();
                }
                let [left, top, right, bottom] = state.edges.map(|e| e.position);
                // Вытянутая капля тоньше
                let thin = ((right - left - (goal[2] - goal[0])) * 0.05).clamp(0., 4.);
                let body = Bounds::from_corners(
                    capsule.origin + point(px(left), px(top + thin)),
                    capsule.origin + point(px(right), px(bottom - thin)),
                );
                window.paint_quad(fill(body, rgba(color)).corner_radii(px(radius - thin)));
            },
        )
        .absolute()
        .inset_0()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn drop_stretches_and_arrives() {
        let mut state = State::default();
        assert!(!state.advance([0., 0., 100., 40.], 0.));
        let goal = [500., 0., 620., 40.];
        let (mut widest, mut frames) = (0f32, 0);
        while state.advance(goal, 1. / 60.) {
            let [left, _, right, _] = state.edges.map(|e| e.position);
            assert!(left >= 0. && right <= 620.5 && right > left);
            widest = widest.max(right - left);
            frames += 1;
            assert!(frames < 60, "капля не остановилась за секунду");
        }
        assert!(widest > 200., "{widest}");
        assert_eq!(state.edges.map(|e| e.position), goal);
    }
}
