//! Memilih resolusi monitor virtual & ukuran stream (logika murni, bebas OS).

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Mode {
    pub w: u32,
    pub h: u32,
    pub hz: u32,
}

const MAX_AREA: f64 = 2560.0 * 1440.0; // batas beban encoder

pub fn aspect_diff(aw: u32, ah: u32, bw: u32, bh: u32) -> f64 {
    ((aw as f64 / ah as f64) / (bw as f64 / bh as f64)).ln().abs()
}

fn even(x: f64) -> u32 {
    (x.round() as u32) & !1
}

/// Mode terbaik untuk layar HP pw x ph: rasio paling mirip, lalu luas piksel dekat target, lalu refresh ~ fps.
pub fn best_mode(modes: &[Mode], pw: u32, ph: u32, fps: u32) -> Option<Mode> {
    let usable = modes.iter().copied().filter(|m| m.w >= 640 && m.h >= 360 && m.hz > 0);
    if pw == 0 || ph == 0 {
        return usable.filter(|m| m.w == 1920 && m.h == 1080).min_by_key(|m| m.hz.abs_diff(fps));
    }
    let target = (pw as f64 * ph as f64).min(MAX_AREA);
    let fps = fps.max(1) as f64;
    let score = |m: &Mode| {
        aspect_diff(m.w, m.h, pw, ph) * 50.0
            + ((m.w as f64 * m.h as f64) / target).ln().abs()
            + (m.hz as f64 - fps).abs() / fps * 0.5
    };
    usable.min_by(|a, b| score(a).total_cmp(&score(b)))
}

/// Ukuran stream (w, h) dan apakah perlu letterbox. Stream selalu berasio sama dengan layar HP
/// supaya tidak melar di HP.
pub fn fit_out(sw: u32, sh: u32, pw: u32, ph: u32) -> ((u32, u32), bool) {
    if sw == 0 || sh == 0 || pw == 0 || ph == 0 || aspect_diff(sw, sh, pw, ph) < 0.03 {
        return ((sw, sh), false);
    }
    let par = pw as f64 / ph as f64;
    let sar = sw as f64 / sh as f64;
    let (mut w, mut h) = if sar > par { (sw as f64, sw as f64 / par) } else { (sh as f64 * par, sh as f64) };
    let k = (MAX_AREA / (w * h)).min(1.0).sqrt();
    w *= k;
    h *= k;
    ((even(w), even(h)), true)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn list() -> Vec<Mode> {
        let mut v = vec![];
        for (w, h) in [(1280, 720), (1920, 1080), (2400, 1080), (2560, 1440), (3840, 2160), (2560, 1600)] {
            for hz in [60, 90, 120] {
                v.push(Mode { w, h, hz });
            }
        }
        v
    }
    #[test]
    fn phone_20_9_picks_exact() {
        assert_eq!(best_mode(&list(), 2400, 1080, 60), Some(Mode { w: 2400, h: 1080, hz: 60 }));
    }
    #[test]
    fn phone_16_9_full_hd() {
        assert_eq!(best_mode(&list(), 1920, 1080, 60), Some(Mode { w: 1920, h: 1080, hz: 60 }));
    }
    #[test]
    fn never_picks_4k_for_big_phone() {
        let m = best_mode(&list(), 3840, 2160, 60).unwrap();
        assert!(m.w * m.h <= 2560 * 1440, "{m:?}");
    }
    #[test]
    fn unknown_phone_falls_back_1080p() {
        assert_eq!(best_mode(&list(), 0, 0, 60), Some(Mode { w: 1920, h: 1080, hz: 60 }));
    }
    #[test]
    fn same_aspect_no_pad() {
        assert_eq!(fit_out(1920, 1080, 2400, 1080).1, true);
        assert_eq!(fit_out(2400, 1080, 2340, 1080).1, false);
    }
    #[test]
    fn letterbox_dims() {
        let ((w, h), pad) = fit_out(1920, 1080, 2400, 1080);
        assert!(pad && w % 2 == 0 && h % 2 == 0);
        assert!((w as f64 / h as f64 - 2400.0 / 1080.0).abs() < 0.01, "{w}x{h}");
    }
}
