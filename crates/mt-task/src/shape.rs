//! A picture in another shape: always whole, with black bars, never cropped (the owner, 2026-12-17).

/// The picture's place in the output. Every number is even: the colour of 4:2:0 lies on pairs of pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Place { pub x: u32, pub y: u32, pub width: u32, pub height: u32 }

/// How the source is stored, and how it is meant to be seen.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Picture { pub width: u32, pub height: u32, /// width of a pixel over its height
    pub pixel_aspect: f64, /// quarter turns, clockwise
    pub turns: u8 }
impl Picture {
    /// The size it is seen at, with square pixels, upright.
    pub fn seen(&self) -> (f64, f64) {
        let pa = if self.pixel_aspect.is_finite() && self.pixel_aspect > 0.0 { self.pixel_aspect } else { 1.0 };
        let (w, h) = (self.width as f64 * pa, self.height as f64);
        if self.turns % 2 == 1 { (h, w) } else { (w, h) }
    }
    pub fn is_plain(&self) -> bool { self.turns % 4 == 0 && (self.pixel_aspect - 1.0).abs() < 1e-6 }
}
fn even(v: f64, most: u32) -> u32 { (((v / 2.0).round() as u32) * 2).clamp(2, most) }

/// The whole picture, as large as the output holds, in its middle.
pub fn fit(p: &Picture, width: u32, height: u32) -> Place {
    let (w, h) = p.seen(); let k = (width as f64 / w).min(height as f64 / h);
    let (mut pw, mut ph) = (even(w * k, width), even(h * k, height));
    // a bar of one pair of pixels is a rounding, not a shape
    if width - pw <= 2 { pw = width; } if height - ph <= 2 { ph = height; }
    Place { x: (width - pw) / 4 * 2, y: (height - ph) / 4 * 2, width: pw, height: ph }
}
/// The output's size when a delivery keeps the source's: what is seen, made even.
pub fn own_size(p: &Picture) -> (u32, u32) { let (w, h) = p.seen(); let up = |v: f64| (v.round() as u32).max(2).next_multiple_of(2); (up(w), up(h)) }

/// `9x16`, or the size itself when it is no shape with a name.
pub fn label(width: u32, height: u32) -> String {
    const KNOWN: [(u32, u32); 9] = [(16, 9), (9, 16), (1, 1), (4, 5), (5, 4), (4, 3), (3, 4), (2, 3), (3, 2)];
    let r = width as f64 / height.max(1) as f64;
    KNOWN.iter().find(|(w, h)| (r / (*w as f64 / *h as f64) - 1.0).abs() < 0.005).map_or_else(|| format!("{width}x{height}"), |(w, h)| format!("{w}x{h}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    const HD: Picture = Picture { width: 1920, height: 1080, pixel_aspect: 1.0, turns: 0 };
    #[test] fn bars_never_crops() {
        assert_eq!(fit(&HD, 1920, 1080), Place { x: 0, y: 0, width: 1920, height: 1080 });
        assert_eq!(fit(&HD, 1080, 1920), Place { x: 0, y: 656, width: 1080, height: 608 });
        assert_eq!(fit(&HD, 1080, 1080), Place { x: 0, y: 236, width: 1080, height: 608 });
        let tall = Picture { width: 1080, height: 1920, ..HD }; assert_eq!(fit(&tall, 1920, 1080), Place { x: 656, y: 0, width: 608, height: 1080 });
    }
    #[test] fn smaller_is_enlarged_and_always_inside_and_even() {
        assert_eq!(fit(&Picture { width: 640, height: 360, ..HD }, 1920, 1080).width, 1920);
        for w in (100..3000).step_by(137) { for h in (100..3000).step_by(91) { for (ow, oh) in [(1920, 1080), (1080, 1920), (1080, 1350), (1080, 1080)] {
            let p = fit(&Picture { width: w, height: h, ..HD }, ow, oh);
            assert!([p.x, p.y, p.width, p.height].iter().all(|v| v % 2 == 0) && p.x + p.width <= ow && p.y + p.height <= oh);
            assert!(p.width == ow || p.height == oh, "{w}x{h} in {ow}x{oh}: {p:?}");
        } } }
    }
    #[test] fn anamorphic_and_turned_pictures_as_they_are_seen() {
        assert_eq!(fit(&Picture { width: 1440, height: 1080, pixel_aspect: 4.0 / 3.0, turns: 0 }, 1920, 1080).width, 1920);
        let phone = Picture { width: 1920, height: 1080, pixel_aspect: 1.0, turns: 1 }; assert_eq!(fit(&phone, 1080, 1920), Place { x: 0, y: 0, width: 1080, height: 1920 }); assert_eq!(own_size(&phone), (1080, 1920));
        assert_eq!(own_size(&Picture { width: 1279, height: 719, ..HD }), (1280, 720));
    }
    #[test] fn labels() { for (w, h, l) in [(1920, 1080, "16x9"), (1080, 1350, "4x5"), (3840, 2160, "16x9"), (4096, 2160, "4096x2160"), (1080, 1080, "1x1")] { assert_eq!(label(w, h), l); } }
}
