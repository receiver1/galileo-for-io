//! Вид «жидкое стекло»: фон окна, палитры и стеклянные панели.
//!
//! GPUI не размывает то, что лежит под элементом. Но фон окна наш и неподвижный,
//! поэтому панель рисует кусок заранее размытой копии фона ровно со своего места.

use gpui::{
    App, Bounds, BoxShadow, Corners, Div, Hsla, Pixels, Point, RenderImage, Size, Window, canvas,
    div, fill, linear_color_stop, linear_gradient, point, prelude::*, px, rgb, rgba, size,
};
use gpui_component::{ActiveTheme, Theme};
use image::{DynamicImage, ImageDecoder, ImageReader, imageops::FilterType, metadata::Orientation};
use std::{path::Path, sync::Arc};

/// Размер, в котором нарисован фон. Окно другого размера заполняется с обрезкой краёв.
const W: f32 = 1240.;
const H: f32 = 900.;

/// Сдвиг фона у самого края линзы в долях её толщины. Больше 0.5 даёт зеркальный край.
const LENS_SHIFT: f32 = 1.6;

/// Цвета в виде 0xRRGGBBAA.
pub struct Palette {
    /// Без прозрачности: небо сверху и снизу, затем полосы сияния.
    wallpaper: [u32; 5],
    /// Сила сияния.
    glow: f32,
    /// Оттенок стекла и его доля.
    glass: (u32, f32),
    rim: u32,
    drop: u32,
    pub ink: u32,
    pub muted: u32,
    /// Подложка кнопок и полей на стекле.
    pub field: u32,
    /// Выбранный вариант.
    pub thumb: u32,
    pub cap: u32,
    pub cap_hover: u32,
    /// Заливка клавиши.
    pub depth: u32,
    track: u32,
    pub switch_off: u32,
    pub warn: u32,
    pub error: u32,
}

pub const ACCENT: u32 = 0x0a72e0ff;
pub const GREEN: u32 = 0x2a9d4aff;
pub const WHITE: u32 = 0xffffffff;

const DARK: Palette = Palette {
    wallpaper: [0x050b18, 0x0a1c2c, 0x1fae93, 0x2f7fd0, 0x23c08a],
    glow: 0.62,
    glass: (0x0c1820, 0.56),
    rim: 0xffffff57,
    drop: 0x00000057,
    ink: WHITE,
    muted: 0xd5dee3ff,
    field: 0xffffff1f,
    thumb: 0xffffff42,
    cap: 0xffffff2b,
    cap_hover: 0xffffff45,
    depth: 0x2692ffc7,
    track: 0x5cb4ffff,
    switch_off: 0xffffff42,
    warn: 0xffc078ff,
    error: 0xffb8adff,
};

const LIGHT: Palette = Palette {
    wallpaper: [0xdfeaf6, 0xeef5f3, 0x8fdcc6, 0x9cc6f2, 0xa6e3c4],
    glow: 0.85,
    glass: (0xffffff, 0.58),
    rim: 0xfffffff2,
    drop: 0x163e5433,
    ink: 0x0d1b23ff,
    muted: 0x34454fff,
    field: 0x102a3a17,
    thumb: WHITE,
    cap: 0xffffffc7,
    cap_hover: 0xfffffff2,
    depth: 0x50a8ff9e,
    track: ACCENT,
    switch_off: 0x102a3a47,
    warn: 0x8a3a00ff,
    error: 0x9c1c14ff,
};

type Color = [f32; 3];
/// Полосы сияния: высота, размах волны, её длина, сдвиг и высота лучей.
const RIBBONS: [[f32; 5]; 3] = [
    [400., 90., 210., 0.4, 330.],
    [640., 70., 170., 2.6, 300.],
    [850., 55., 260., 4.4, 230.],
];

/// Яркость полосы в точке, от 0 до 1: снизу резкий край, вверх уходят лучи.
fn ribbon([level, swing, length, shift, rays]: [f32; 5], x: f32, y: f32) -> f32 {
    let phase = x / length + shift;
    let height = level + swing * (phase.sin() + 0.45 * (phase * 2.3 + shift).sin()) - y;
    let ray = 0.72 + 0.18 * (x / 23. + shift).sin() + 0.1 * (x / 9.7 + phase.sin() * 3.).sin();
    let fade = if height < 0. {
        (height / 9.).exp()
    } else {
        (-height / (rays * ray * 0.45)).exp()
    };
    fade * ray
}

fn color(hex: u32) -> Color {
    let c = rgb(hex);
    [c.r, c.g, c.b]
}

fn mix(a: Color, b: Color, t: f32) -> Color {
    let t = t.clamp(0., 1.);
    std::array::from_fn(|i| a[i] + (b[i] - a[i]) * t)
}

#[derive(Clone)]
struct Bitmap {
    width: usize,
    height: usize,
    pixels: Vec<Color>,
}

impl Bitmap {
    /// Фон, уменьшенный или увеличенный в `scale` раз.
    fn wallpaper(scale: f32, palette: &Palette) -> Self {
        let (width, height) = ((W * scale) as usize, (H * scale) as usize);
        let [top, bottom, ribbons @ ..] = palette.wallpaper.map(color);
        let pixels = (0..width * height)
            .map(|i| {
                let x = ((i % width) as f32 + 0.5) / scale;
                let y = ((i / width) as f32 + 0.5) / scale;
                let sky = mix(top, bottom, y / H);
                RIBBONS.iter().zip(ribbons).fold(sky, |c, (&shape, light)| {
                    mix(c, light, ribbon(shape, x, y) * palette.glow)
                })
            })
            .collect();
        Self {
            width,
            height,
            pixels,
        }
    }

    /// Своя картинка, уменьшенная так, чтобы закрыть фон того же размера.
    fn photo(photo: &DynamicImage, scale: f32, palette: &Palette) -> Self {
        let (w, h) = (photo.width() as f32, photo.height() as f32);
        let fit = (W * scale / w).max(H * scale / h).min(1.);
        let small = photo.resize_exact(
            (w * fit).round().max(1.) as u32,
            (h * fit).round().max(1.) as u32,
            FilterType::CatmullRom,
        );
        let (width, height) = (small.width() as usize, small.height() as usize);
        let base = color(palette.wallpaper[1]);
        let pixels = small
            .into_rgba8()
            .pixels()
            .map(|p| {
                let [r, g, b, a] = p.0.map(|v| f32::from(v) / 255.);
                // Прозрачное закрашено небом
                mix(base, [r, g, b], a)
            })
            .collect();
        Self {
            width,
            height,
            pixels,
        }
    }

    /// Три прохода усреднения почти неотличимы от размытия по Гауссу.
    fn blur(&mut self, radius: usize) {
        for _ in 0..3 {
            for row in 0..self.height {
                self.blur_line(row * self.width, 1, self.width, radius);
            }
            for col in 0..self.width {
                self.blur_line(col, self.width, self.height, radius);
            }
        }
    }

    fn blur_line(&mut self, start: usize, step: usize, len: usize, radius: usize) {
        let line: Vec<Color> = (0..len).map(|i| self.pixels[start + i * step]).collect();
        for i in 0..len {
            let window =
                (0..=2 * radius).map(|d| line[(i + d).saturating_sub(radius).min(len - 1)]);
            let sum = window.fold([0.; 3], |a, b| std::array::from_fn(|k| a[k] + b[k]));
            self.pixels[start + i * step] = sum.map(|v| v / (2 * radius + 1) as f32);
        }
    }

    /// Насыщеннее и ближе к `tint`: текст на стекле должен читаться.
    fn tint(&mut self, saturation: f32, tint: Color, amount: f32) {
        for c in &mut self.pixels {
            let grey = 0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2];
            *c = mix(
                c.map(|v| (grey + (v - grey) * saturation).clamp(0., 1.)),
                tint,
                amount,
            );
        }
    }

    fn into_image(self) -> Arc<RenderImage> {
        // GPUI ждёт порядок BGRA
        let bytes = self
            .pixels
            .iter()
            .flat_map(|&[r, g, b]| [b, g, r, 1.].map(|v| (v * 255.).round() as u8))
            .collect();
        let buffer = image::RgbaImage::from_raw(self.width as u32, self.height as u32, bytes)
            .expect("по четыре байта на пиксель");
        Arc::new(RenderImage::new(vec![image::Frame::new(buffer)]))
    }
}

/// Открывает картинку для фона. Тип определяет по содержимому, а не по имени.
pub fn open_photo(path: &Path) -> Result<DynamicImage, String> {
    let open = || {
        let mut decoder = ImageReader::open(path)?
            .with_guessed_format()?
            .into_decoder()?;
        let turn = decoder.orientation().unwrap_or(Orientation::NoTransforms);
        let mut photo = DynamicImage::from_decoder(decoder)?;
        photo.apply_orientation(turn);
        // Больше экрана не нужно, а память картинка занимала бы всё время
        Ok(if photo.width().max(photo.height()) > 3840 {
            photo.resize(3840, 3840, FilterType::CatmullRom)
        } else {
            photo
        })
    };
    open().map_err(|e: image::ImageError| format!("Картинка не открылась: {e}"))
}

/// Где лежит картинка, закрывающая окно целиком.
fn cover(image: &RenderImage, view: Size<Pixels>) -> Bounds<Pixels> {
    let own = image.size(0).map(|side| side.0 as f32);
    let scale = (view.width / px(own.width)).max(view.height / px(own.height));
    let full = own.map(|side| px(side * scale));
    let origin = point(
        (view.width - full.width) / 2.,
        // Лицо на портретах выше середины
        (view.height - full.height) * 0.25,
    );
    Bounds::new(origin, full)
}

fn paint(
    image: &Arc<RenderImage>,
    bounds: Bounds<Pixels>,
    whole: Bounds<Pixels>,
    radius: f32,
    window: &mut Window,
) {
    let corners = Corners::all(px(radius));
    if let Err(e) = window.paint_image(bounds, whole, corners, image.clone(), 0, false) {
        eprintln!("Фон не нарисован: {e:#}");
    }
}

/// Рисует `image` на всё окно, но показывает только место самого элемента.
/// Берёт наименьшую копию, которую не придётся растягивать: видеокарта сжимает грубо.
fn backdrop(images: &[Arc<RenderImage>]) -> impl IntoElement + use<> {
    let images = images.to_vec();
    canvas(
        |_, _, _| (),
        move |bounds, _, window, _| {
            let view = window.viewport_size();
            let covers = |image: &&Arc<RenderImage>| {
                let (own, scale) = (image.size(0), window.scale_factor());
                own.width.0 as f32 >= f32::from(view.width) * scale
                    && own.height.0 as f32 >= f32::from(view.height) * scale
            };
            // Копии идут от большой к малой
            let Some(image) = images.iter().rfind(covers).or(images.first()).cloned() else {
                return;
            };
            paint(&image, bounds, cover(&image, view), 0., window);
        },
    )
    .absolute()
    .inset_0()
}

/// Круглое пятно света, к краю гаснет до нуля.
fn glow(power: f32) -> Arc<RenderImage> {
    let buffer = image::RgbaImage::from_fn(256, 256, |x, y| {
        let away = (x as f32 - 127.5).hypot(y as f32 - 127.5) / 118.;
        let light = (1. - away).max(0.).powi(2) * power;
        image::Rgba([255, 255, 255, (light * 255.).round() as u8])
    });
    Arc::new(RenderImage::new(vec![image::Frame::new(buffer)]))
}

/// Рисует пятно внутри `glass`. Крайние точки картинки отрезаны: на них видеокарта
/// подмешивает соседа по текстуре, и по границе пятна идёт линия.
fn shine_on(
    spot: &Arc<RenderImage>,
    glass: Bounds<Pixels>,
    whole: Bounds<Pixels>,
    radius: f32,
    window: &mut Window,
) {
    let inner = whole.inset(px(8.));
    if glass.intersects(&inner) {
        paint(spot, glass.intersect(&inner), whole, radius, window);
    }
}

fn around(center: Point<Pixels>, radius: f32) -> Bounds<Pixels> {
    Bounds::centered_at(center, size(px(radius * 2.), px(radius * 2.)))
}

/// Во сколько раз увеличить фон вокруг середины панели, чтобы на расстоянии `half`
/// от неё был виден фон, лежащий на `shift` ближе к середине.
fn magnify(half: f32, shift: f32) -> f32 {
    half / (half - shift.min(half * 0.6)).max(1.)
}

/// Стеклянная линза. Своих шейдеров в GPUI нет, поэтому скруглённый край собран из
/// вложенных слоёв: каждый на пиксель глубже и преломляет фон слабее предыдущего.
fn lens(
    copies: &[Arc<RenderImage>],
    [spark, haze]: &[Arc<RenderImage>; 2],
    radius: f32,
    rim: u32,
) -> impl IntoElement + use<> {
    let (copies, spark, haze) = (copies.to_vec(), spark.clone(), haze.clone());
    canvas(
        |_, _, _| (),
        move |bounds, _, window, _| {
            let view = window.viewport_size();
            let mouse = window.mouse_position();
            let lit = window.is_window_hovered();
            let (w, h) = (f32::from(bounds.size.width), f32::from(bounds.size.height));
            let depth = (radius * 0.6).min(w.min(h) * 0.25).max(1.).floor();
            for step in 0..=depth as usize {
                let inset = step as f32;
                let left = 1. - inset / depth;
                let copy = ((1. - left) * copies.len().saturating_sub(1) as f32).round() as usize;
                let Some(image) = copies.get(copy) else {
                    return;
                };
                let shift = LENS_SHIFT * depth * left * left;
                let kx = magnify(w / 2. - inset, shift);
                let ky = magnify(h / 2. - inset, shift);
                let (flat, middle) = (cover(image, view), bounds.center());
                let whole = Bounds::new(
                    point(
                        middle.x + (flat.origin.x - middle.x) * kx,
                        middle.y + (flat.origin.y - middle.y) * ky,
                    ),
                    size(flat.size.width * kx, flat.size.height * ky),
                );
                let ring = bounds.inset(px(inset));
                let round = (radius - inset).max(0.);
                paint(image, ring, whole, round, window);
                if step == 0 {
                    // Свет падает слева сверху и выходит справа снизу. Следующий слой
                    // закроет всё, кроме контура
                    for (angle, power) in [(135., 1.), (315., 0.7)] {
                        let light = Hsla::from(rgba(rim));
                        let shine = linear_gradient(
                            angle,
                            linear_color_stop(light.opacity(power), 0.),
                            linear_color_stop(light.opacity(0.12), 0.55),
                        );
                        window.paint_quad(fill(ring, shine).corner_radii(px(round)));
                    }
                }
                // Контур в два пикселя: в один свет мышки почти не виден
                if lit && step < 2 {
                    shine_on(&spark, ring, around(mouse, 150.), round, window);
                }
            }
            if lit {
                shine_on(&haze, bounds, around(mouse, 170.), radius, window);
            }
        },
    )
    .absolute()
    .inset_0()
}

pub fn shadow(y: f32, blur: f32, spread: f32, color: u32) -> BoxShadow {
    BoxShadow::new(px(0.), px(y), Hsla::from(rgba(color)))
        .blur_radius(px(blur))
        .spread_radius(px(spread))
}

pub struct Glass {
    pub palette: &'static Palette,
    /// Своя картинка вместо сияния.
    pub has_photo: bool,
    /// Один рисунок в разных размерах, от большого к малому.
    wallpaper: Vec<Arc<RenderImage>>,
    /// Копии фона для стекла: от прозрачного края к матовой середине.
    frosted: Vec<Arc<RenderImage>>,
    /// Свет мышки: на контуре и на самом стекле.
    glow: [Arc<RenderImage>; 2],
}

impl Glass {
    /// Берёт тему системы и красит под неё готовые поля и ползунки.
    pub fn sync_theme(window: &mut Window, cx: &mut App) -> &'static Palette {
        Theme::sync_system_appearance(Some(window), cx);
        let palette = if cx.theme().is_dark() { &DARK } else { &LIGHT };
        Theme::update(cx, |theme| {
            let color = |hex| Hsla::from(rgba(hex));
            theme.colors.foreground = color(palette.ink);
            theme.colors.muted_foreground = color(palette.muted);
            theme.colors.caret = color(palette.ink);
            theme.colors.ring = color(palette.ink);
            theme.colors.slider_bar = color(palette.track);
            theme.colors.slider_thumb = color(WHITE);
        });
        palette
    }

    /// Пока картинки не готовы: один цвет неба.
    pub fn plain(palette: &'static Palette) -> Self {
        Self {
            palette,
            has_photo: false,
            wallpaper: Vec::new(),
            frosted: Vec::new(),
            glow: [glow(0.55), glow(0.14)],
        }
    }

    /// Готовит картинки. Это долго, поэтому только не в потоке окна.
    pub fn draw(photo: Option<DynamicImage>, palette: &'static Palette) -> Self {
        let draw = |scale| match &photo {
            Some(photo) => Bitmap::photo(photo, scale, palette),
            None => Bitmap::wallpaper(scale, palette),
        };
        // Сияние гладкое, ему хватает одного размера. Картинка нужна и во весь экран 4K
        let scales: &[f32] = if photo.is_some() {
            &[3.1, 1.6, 1.05]
        } else {
            &[1.5]
        };
        // Оттенок густеет поровну, иначе на крае видны полосы
        let (half, quarter) = (draw(0.5), draw(0.25));
        let blurs = [1, 1, 2, 3].map(|radius| (&half, radius));
        let softer = [2, 2, 3, 3, 4, 4, 5, 5].map(|radius| (&quarter, radius));
        let steps = [&blurs[..], &softer[..]].concat();
        let last = (steps.len() - 1) as f32;
        let frosted = (0u8..)
            .zip(steps)
            .map(|(i, (source, radius))| {
                let share = 0.4 + 0.6 * f32::from(i) / last;
                let mut copy = source.clone();
                copy.blur(radius);
                if photo.is_some() {
                    // Картинка бывает и светлой, а текст на стекле белый
                    copy.tint(1., color(palette.wallpaper[1]), 0.25 * share);
                }
                copy.tint(1.6, color(palette.glass.0), palette.glass.1 * share);
                copy.into_image()
            })
            .collect();
        Self {
            has_photo: photo.is_some(),
            wallpaper: scales.iter().map(|&s| draw(s).into_image()).collect(),
            frosted,
            ..Self::plain(palette)
        }
    }

    /// Освобождает видеопамять, когда тема сменилась.
    pub fn release(self, window: &mut Window) {
        for image in self
            .wallpaper
            .into_iter()
            .chain(self.frosted)
            .chain(self.glow)
        {
            if let Err(e) = window.drop_image(image) {
                eprintln!("Старый фон не освобождён: {e:#}");
            }
        }
    }

    pub fn wallpaper(&self) -> Div {
        // Заголовок и нижняя строка лежат прямо на фоне: под своей картинкой нужна тень
        let shade = |angle| {
            let from = Hsla::from(rgb(self.palette.wallpaper[0]));
            div().absolute().left_0().right_0().bg(linear_gradient(
                angle,
                linear_color_stop(from.opacity(0.85), 0.35),
                linear_color_stop(from.opacity(0.), 1.),
            ))
        };
        div()
            .absolute()
            .inset_0()
            .bg(rgb(self.palette.wallpaper[0]))
            .child(backdrop(&self.wallpaper))
            .when(self.has_photo, |d| {
                d.child(shade(180.).top_0().h(px(170.)))
                    .child(shade(0.).bottom_0().h(px(150.)))
            })
    }

    pub fn panel(&self, radius: f32) -> Div {
        let p = self.palette;
        div()
            .relative()
            .rounded(px(radius))
            .shadow(vec![shadow(14., 34., -8., p.drop)])
            .child(lens(&self.frosted, &self.glow, radius, p.rim))
            .child(div().absolute().inset_0().rounded(px(radius)).shadow(vec![
                shadow(8., 16., -12., p.rim).inset(),
                shadow(-10., 18., -14., p.rim).inset(),
            ]))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn photo_covers_the_window() {
        for (w, h) in [(4000, 1000), (900, 3000)] {
            let photo = DynamicImage::new_rgba8(w, h);
            let map = Bitmap::photo(&photo, 0.25, &DARK);
            assert!(
                map.width >= 310 && map.height >= 225,
                "{}x{}",
                map.width,
                map.height
            );
            assert_eq!(map.pixels.len(), map.width * map.height);
            // Полностью прозрачная картинка становится небом, а не чёрным
            assert!((map.pixels[0][2] - color(DARK.wallpaper[1])[2]).abs() < 0.01);
        }
    }

    #[test]
    fn lens_bends_only_the_edge() {
        // Край панели шириной 200 показывает точку на 20 ближе к середине
        assert!((100. / magnify(100., 20.) - 80.).abs() < 0.001);
        assert_eq!(magnify(100., 0.), 1.);
        // На маленькой кнопке фон не выворачивается
        assert!((1. ..=2.6).contains(&magnify(10., 50.)));
    }

    #[test]
    fn wallpaper_and_blur_match() {
        // Вдали от сияния размытие почти не меняет цвет, значит копия не съезжает
        let sharp = Bitmap::wallpaper(0.25, &DARK);
        let mut soft = Bitmap::wallpaper(0.25, &DARK);
        soft.blur(6);
        let at = 20 * sharp.width + 40;
        assert!((0..3).all(|i| (sharp.pixels[at][i] - soft.pixels[at][i]).abs() < 0.02));
    }
}
