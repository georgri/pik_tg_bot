use crate::model::{time, Flat};
use anyhow::Result;
use font8x8::{UnicodeFonts, BASIC_FONTS};
use std::collections::VecDeque;
const WIDTH: usize = 800;
const HEIGHT: usize = 360;
struct Canvas(Vec<u8>);
impl Canvas {
    fn pixel(&mut self, x: i32, y: i32, rgb: [u8; 3]) {
        if (0..WIDTH as i32).contains(&x) && (0..HEIGHT as i32).contains(&y) {
            let i = (y as usize * WIDTH + x as usize) * 3;
            self.0[i..i + 3].copy_from_slice(&rgb)
        }
    }
    fn line(&mut self, a: (i32, i32), b: (i32, i32), rgb: [u8; 3]) {
        let dx = b.0 - a.0;
        let dy = b.1 - a.1;
        let steps = dx.abs().max(dy.abs()).max(1);
        for i in 0..=steps {
            self.pixel(a.0 + dx * i / steps, a.1 + dy * i / steps, rgb)
        }
    }
    fn label(&mut self, x: i32, y: i32, s: &str, rgb: [u8; 3]) {
        for (i, c) in s.chars().enumerate() {
            if let Some(g) = BASIC_FONTS.get(c) {
                for (j, bits) in g.iter().enumerate() {
                    for k in 0..8 {
                        if bits & (1 << k) != 0 {
                            self.pixel(x + i as i32 * 8 + k, y + j as i32, rgb)
                        }
                    }
                }
            }
        }
    }
}
pub fn render(base: &Flat, all: &[Flat]) -> Result<Vec<u8>> {
    let mut points = vec![];
    for f in all {
        if f.id != base.id
            && f.rooms == base.rooms
            && f.finish_type == base.finish_type
            && f.area >= base.area * 0.95
            && f.area <= base.area * 1.05
            && base.area >= f.area * 0.95
            && base.area <= f.area * 1.05
        {
            for p in f.history().into_iter().filter(|p| p.price > 0) {
                points.push((time(&p.date), p.price, f.status == "reserve"))
            }
        }
    }
    if points.is_empty() {
        return Ok(vec![]);
    }
    points.sort_by_key(|p| p.0);
    let mut series = [Vec::new(), Vec::new()];
    for (side, out) in series.iter_mut().enumerate() {
        let mut queue: VecDeque<(i64, i64)> = VecDeque::new();
        for &(date, price, reserved) in &points {
            while queue.front().is_some_and(|p| p.0 < date - 14 * 86400) {
                queue.pop_front();
            }
            if side == 1 && !reserved {
                continue;
            }
            while queue
                .back()
                .is_some_and(|p| if side == 0 { p.1 > price } else { p.1 < price })
            {
                queue.pop_back();
            }
            queue.push_back((date, price));
            let value = queue[0].1;
            match out.last_mut() {
                Some((_, v)) if *v == value => {}
                Some((dt, v)) if date - *dt < 86400 => *v = value,
                _ => out.push((date, value)),
            }
        }
    }
    let x0 = points.first().unwrap().0;
    let x1 = points.last().unwrap().0;
    let min = series.iter().flatten().map(|p| p.1).min().unwrap_or(0);
    let max = series.iter().flatten().map(|p| p.1).max().unwrap_or(min);
    let black = [39, 44, 55];
    let colors = [[24, 110, 161], [191, 91, 36]];
    let mut c = Canvas(vec![255; WIDTH * HEIGHT * 3]);
    c.label(68, 12, "SIMILAR FLATS  /  ROLLING 14-DAY PRICES", black);
    for i in 0..5 {
        let y = 310 - i * 63;
        c.line((70, y), (778, y), [218, 225, 230]);
        c.label(
            4,
            y - 4,
            &format!("{:.2}M", (min + (max - min) * i as i64 / 4) as f64 / 1e6),
            black,
        )
    }
    for (i, s) in series.iter().enumerate() {
        let pos = |(d, v): (i64, i64)| {
            (
                70 + ((d - x0) as f64 / (x1 - x0).max(1) as f64 * 708.) as i32,
                310 - ((v - min) as f64 / (max - min).max(1) as f64 * 252.) as i32,
            )
        };
        let mut last = None;
        for &p in s {
            let at = pos(p);
            c.line(last.unwrap_or(at), at, colors[i]);
            c.pixel(at.0, at.1 - 1, colors[i]);
            last = Some(at)
        }
    }
    for (x, d) in [(70, x0), (694, x1)] {
        if let Some(dt) = chrono::DateTime::from_timestamp(d, 0) {
            c.label(x, 321, &dt.format("%Y-%m-%d").to_string(), black)
        }
    }
    c.label(70, 341, "MINIMUM", colors[0]);
    if !series[1].is_empty() {
        c.label(185, 341, "RESERVED MAXIMUM", colors[1])
    }
    let mut bytes = vec![];
    {
        let mut enc = png::Encoder::new(&mut bytes, WIDTH as u32, HEIGHT as u32);
        enc.set_color(png::ColorType::Rgb);
        enc.set_depth(png::BitDepth::Eight);
        enc.write_header()?.write_image_data(&c.0)?;
    }
    Ok(bytes)
}
