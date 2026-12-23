//! xrdp's refused sign-in: a host without NLA logs
//! the account of the Client Info PDU on itself, and xrdp (0.9 and 0.10) sends nothing on the wire
//! when that fails. Its own window manager draws its "Connection Log" window over its plain
//! background instead, and waits for a person to read it. The edge asks no one: `salsa frame`
//! tells it when a picture shows that window ([`log_window`]), and the edge ends a tls target's
//! open `auth_failed` while it holds it; when a picture is first more than a plain screen
//! ([`drawn`]), after which the open goes on if no refusal follows; and when a picture can't be
//! xrdp's own at all ([`desktop`]), at which the open goes on at once.
//!
//! The window is xrdp's `xrdp_wm_show_log`: at 10, 10 of the primary monitor (2, 2 on a screen
//! too small for it), 400 × 400 unless xrdp scales it, drawn by `xrdp_bitmap_invalidate` as a
//! window of its own toolkit's: a background, a light line inside its top and left edges, a dark
//! line inside its bottom and right ones, a black line on the bottom and right edges, and a title
//! bar from 3, 3. The colours are xrdp.ini's, so only how they lie is read, never what they are:
//! each line one colour from end to end, the four of them, the background and the title bar each
//! other than its neighbour. The window is found only whole: xrdp 0.9 draws it over several
//! bitmaps, and the picture that has its last one is the first to match.

use crate::model::Surface;

/// Where xrdp puts its log window: 10, 10, or 2, 2 when the screen is smaller than the window.
const PLACES: [(usize, usize); 2] = [(10, 10), (2, 2)];
/// The smallest log window looked for: xrdp's is 400 × 400 at its smallest scale, or the screen
/// less 4.
const MIN_SIDE: usize = 100;
/// The title bar's height: its font's height and 5, from 3 pixels below the window's top.
const TITLE: std::ops::RangeInclusive<usize> = 8..=64;

/// Whether a picture is more than a plain screen, from [`crate::tiles::Tiles::plain`]: the
/// commonest of its whole tiles is under 95% of them. xrdp's own screen while it logs on is plain
/// (0.10's has a stray pixel), and a desktop isn't: the edge's held open goes on once the host drew
/// one with no refusal.
pub fn drawn((most, whole): (usize, usize)) -> bool {
    whole > 0 && most * 20 < whole * 19
}

/// How far inside the screen's top and left edges xrdp's log window begins, at the least
/// ([`PLACES`]): the rows above and the columns left of it are xrdp's background.
const EDGE: usize = 2;
/// The most pixels of the edges that may differ from their commonest colour in a picture that
/// can still be xrdp's own: a stray pixel or two, as xrdp 0.10 leaves on its plain screen.
const STRAY: usize = 8;

/// Whether `picture` can't be xrdp's own screen, with or without its log window, whole or
/// drawn in part: xrdp draws its screen one colour and its log window from [`PLACES`] in, so the
/// screen's top [`EDGE`] rows and left [`EDGE`] columns are one colour whatever it has drawn
/// of the window so far. A picture whose edges have more than [`STRAY`] pixels of another colour
/// is a desktop the host drew: its wallpaper, a panel, a window at the edge. A desktop whose
/// edges are one colour isn't told apart here, and waits as before ([`drawn`]).
pub fn desktop(picture: &Surface) -> bool {
    let (w, h) = (usize::from(picture.width), usize::from(picture.height));
    if w <= EDGE || h <= EDGE {
        return false;
    }
    // The edges' pixels: the top rows whole, then the left columns under them.
    let edges = (0..EDGE)
        .flat_map(|y| (0..w).map(move |x| (x, y)))
        .chain((EDGE..h).flat_map(|y| (0..EDGE).map(move |x| (x, y))));
    let mut colours: std::collections::HashMap<[u8; 3], usize> = std::collections::HashMap::new();
    let mut total = 0usize;
    for (x, y) in edges {
        if let Some(colour) = at(picture, x, y) {
            *colours.entry(colour).or_default() += 1;
            total += 1;
        }
    }
    let commonest = colours.values().copied().max().unwrap_or(0);
    total - commonest > STRAY
}

/// Whether `picture` shows xrdp's Connection Log window, whole.
pub fn log_window(picture: &Surface) -> bool {
    PLACES.iter().any(|&(x, y)| window_at(picture, x, y))
}

/// The pixel at `x`, `y` as RGB: `None` outside the picture.
fn at(p: &Surface, x: usize, y: usize) -> Option<[u8; 3]> {
    let (w, h) = (usize::from(p.width), usize::from(p.height));
    if x >= w || y >= h {
        return None;
    }
    let i = (y * w + x) * 4;
    Some([p.pixels[i], p.pixels[i + 1], p.pixels[i + 2]])
}

/// Every pixel from `from` for `n` steps of `step` is `colour`.
fn line(
    p: &Surface,
    from: (usize, usize),
    step: (usize, usize),
    n: usize,
    colour: [u8; 3],
) -> bool {
    (0..n).all(|i| at(p, from.0 + i * step.0, from.1 + i * step.1) == Some(colour))
}

/// How many pixels from `from`, by `step`, are `colour` in a row.
fn run(p: &Surface, from: (usize, usize), step: (usize, usize), colour: [u8; 3]) -> usize {
    let mut n = 0;
    while at(p, from.0 + n * step.0, from.1 + n * step.1) == Some(colour) {
        n += 1;
    }
    n
}

/// xrdp's window with its top-left corner at `x`, `y`.
fn window_at(p: &Surface, x: usize, y: usize) -> bool {
    const RIGHT: (usize, usize) = (1, 0);
    const DOWN: (usize, usize) = (0, 1);
    let (Some(bg), Some(light)) = (at(p, x, y), at(p, x + 1, y + 1)) else {
        return false;
    };
    if bg == light {
        return false;
    }
    // The light line inside the top edge ends at the dark one inside the right edge, the black
    // edge beside it: the window's width. The left one, at the bottom's: its height.
    let width = run(p, (x + 1, y + 1), RIGHT, light) + 3;
    let height = run(p, (x + 1, y + 1), DOWN, light) + 3;
    if width < MIN_SIDE || height < MIN_SIDE {
        return false;
    }
    let (right, bottom) = (x + width - 1, y + height - 1);
    let (Some(dark), Some(black)) = (at(p, right - 1, y + 1), at(p, right, y + 1)) else {
        return false;
    };
    if dark == light || dark == black || black == bg {
        return false;
    }
    // Each edge's lines, whole: the background on the top and left, the light lines inside
    // them, the dark lines inside the bottom and right, and the black bottom and right edges.
    let edges = line(p, (x, y), RIGHT, width - 1, bg)
        && line(p, (x, y), DOWN, height - 1, bg)
        && line(p, (x + 1, y + 1), RIGHT, width - 3, light)
        && line(p, (x + 1, y + 1), DOWN, height - 3, light)
        && line(p, (x + 1, bottom - 1), RIGHT, width - 2, dark)
        && line(p, (right - 1, y + 1), DOWN, height - 2, dark)
        && line(p, (x, bottom), RIGHT, width, black)
        && line(p, (right, y), DOWN, height, black);
    if !edges {
        return false;
    }
    // The title bar, from 3, 3 to 3 short of the right edge, one colour down both its ends (its
    // caption is drawn from 4, 4), with the background under it.
    let Some(bar) = at(p, x + 3, y + 3) else {
        return false;
    };
    if bar == bg {
        return false;
    }
    let title = run(p, (x + 3, y + 3), DOWN, bar);
    TITLE.contains(&title)
        && line(p, (right - 2, y + 3), DOWN, title, bar)
        && at(p, x + 3, y + 3 + title) == Some(bg)
        && at(p, right - 2, y + 3 + title) == Some(bg)
}

#[cfg(test)]
mod tests {
    use super::*;

    const GREY: [u8; 3] = [0xde, 0xde, 0xde];
    const WHITE: [u8; 3] = [0xff, 0xff, 0xff];
    const DARK: [u8; 3] = [0x80, 0x80, 0x80];
    const BLACK: [u8; 3] = [0, 0, 0];
    const BLUE: [u8; 3] = [0x00, 0x9c, 0xb5];
    const SCREEN: [u8; 3] = [0x00, 0x30, 0x57];

    fn surface(width: u16, height: u16, colour: [u8; 3]) -> Surface {
        let mut pixels = Vec::new();
        for _ in 0..usize::from(width) * usize::from(height) {
            pixels.extend_from_slice(&[colour[0], colour[1], colour[2], 255]);
        }
        Surface {
            id: 0,
            width,
            height,
            pixels,
        }
    }

    fn fill(p: &mut Surface, x: usize, y: usize, w: usize, h: usize, colour: [u8; 3]) {
        let pw = usize::from(p.width);
        for yy in y..y + h {
            for xx in x..x + w {
                if xx < pw && yy < usize::from(p.height) {
                    let i = (yy * pw + xx) * 4;
                    p.pixels[i..i + 3].copy_from_slice(&colour);
                }
            }
        }
    }

    /// The window as `xrdp_bitmap_invalidate` draws a `WND_TYPE_WND`, its title bar `title`
    /// high, with some text: the caption's and the log's.
    fn draw(p: &mut Surface, x: usize, y: usize, w: usize, h: usize, title: usize) {
        fill(p, x, y, w, h, GREY);
        fill(p, x + 1, y + 1, w - 2, 1, WHITE);
        fill(p, x + 1, y + 1, 1, h - 2, WHITE);
        fill(p, x + 1, y + h - 2, w - 2, 1, DARK);
        fill(p, x + w - 2, y + 1, 1, h - 2, DARK);
        fill(p, x, y + h - 1, w, 1, BLACK);
        fill(p, x + w - 1, y, 1, h, BLACK);
        fill(p, x + 3, y + 3, w - 5, title, BLUE);
        // "Connection Log", and the log's lines.
        fill(p, x + 5, y + 5, 60, title - 4, WHITE);
        for line in 0..4 {
            fill(p, x + 10, y + 40 + line * 16, 200, 10, BLACK);
        }
    }

    #[test]
    fn the_log_window_is_found_where_xrdp_draws_it() {
        let mut p = surface(1280, 800, SCREEN);
        draw(&mut p, 10, 10, 400, 400, 18);
        assert!(log_window(&p));
        // Scaled, as xrdp 0.10 does at a larger scale.
        let mut p = surface(1920, 1080, SCREEN);
        draw(&mut p, 10, 10, 600, 600, 26);
        assert!(log_window(&p));
        // A screen smaller than the window: at 2, 2, the screen's size less 4.
        let mut p = surface(320, 240, SCREEN);
        draw(&mut p, 2, 2, 316, 236, 18);
        assert!(log_window(&p));
    }

    /// A picture `salsa rdp probe` saved, from `testdata/rdp/xrdp`.
    fn saved(name: &str) -> Surface {
        let path = format!(
            "{}/../../testdata/rdp/xrdp/{name}",
            env!("CARGO_MANIFEST_DIR")
        );
        let file = std::fs::File::open(&path).unwrap_or_else(|e| panic!("{path}: {e}"));
        let mut reader = png::Decoder::new(std::io::BufReader::new(file))
            .read_info()
            .unwrap();
        let mut rgb = vec![0; reader.output_buffer_size().unwrap()];
        let info = reader.next_frame(&mut rgb).unwrap();
        assert_eq!(info.color_type, png::ColorType::Rgb, "{path}");
        let mut pixels = Vec::new();
        for px in rgb[..info.buffer_size()].as_chunks::<3>().0 {
            pixels.extend_from_slice(&[px[0], px[1], px[2], 255]);
        }
        Surface {
            id: 0,
            width: u16::try_from(info.width).unwrap(),
            height: u16::try_from(info.height).unwrap(),
            pixels,
        }
    }

    /// A lab's xrdp hosts (xrdp 0.9 and 0.10), a tls target's wrong password, as
    /// `salsa rdp probe` drew it: the log window, found; the rest of the screen, and the window
    /// without its bottom edge, not.
    #[test]
    fn the_lab_hosts_refusals_are_found() {
        for name in ["refused-0.9.png", "refused-0.10.png"] {
            let whole = saved(name);
            assert!(log_window(&whole), "{name}");
            let mut part = whole.clone();
            let (w, h) = (usize::from(part.width), usize::from(part.height));
            fill(&mut part, 0, 300, w, h - 300, BLACK);
            assert!(!log_window(&part), "{name}, drawn in part");
        }
        // The same host with the right password: its Xfce desktop's top left.
        assert!(!log_window(&saved("desktop-0.9.png")));
    }

    /// A picture that can't be xrdp's own: its edges have more than one colour. xrdp's plain
    /// screen (0.10's with its stray pixel, wherever), its log window whole or drawn in part, at
    /// either place, and a screen smaller than the window all keep the edges one colour.
    #[test]
    fn a_desktop_is_told_from_xrdps_own_screen_by_its_edges() {
        // xrdp's own: plain, with strays, and with the window at each stage of being drawn.
        let mut p = surface(1280, 800, SCREEN);
        assert!(!desktop(&p));
        fill(&mut p, 374, 3, 1, 1, BLUE);
        fill(&mut p, 0, 0, 1, 1, BLUE);
        fill(&mut p, 1279, 1, 2, 1, WHITE);
        assert!(!desktop(&p), "strays");
        for part in [40, 200, 400] {
            let mut p = surface(1280, 800, SCREEN);
            draw(&mut p, 10, 10, 400, 400, 18);
            fill(&mut p, 0, 10 + part, 1280, 800, SCREEN);
            assert!(!desktop(&p), "the window's first {part} rows");
        }
        let mut p = surface(320, 240, SCREEN);
        draw(&mut p, 2, 2, 316, 236, 18);
        assert!(!desktop(&p), "a small screen's window, at 2, 2");
        let mut p = surface(1920, 1080, SCREEN);
        draw(&mut p, 10, 10, 600, 600, 26);
        assert!(!desktop(&p), "scaled");
        for name in ["refused-0.9.png", "refused-0.10.png"] {
            assert!(!desktop(&saved(name)), "{name}");
        }
        // A desktop: a panel along the top, a wallpaper that isn't one colour, a window at the
        // left edge; and the lab's Xfce desktop.
        let mut p = surface(1280, 800, SCREEN);
        fill(&mut p, 0, 0, 1280, 24, DARK);
        assert!(
            desktop(&p),
            "a panel along the top, over the wallpaper's left edge"
        );
        let mut p = surface(1280, 800, SCREEN);
        for y in 0..800 {
            fill(&mut p, 0, y, 1280, 1, [0, (y / 4) as u8, 0x57]);
        }
        assert!(desktop(&p), "a wallpaper that isn't one colour");
        let mut p = surface(1280, 800, SCREEN);
        fill(&mut p, 0, 300, 200, 200, WHITE);
        assert!(desktop(&p), "a window at the left edge");
        assert!(desktop(&saved("desktop-0.9.png")));
        // A desktop of one colour at its edges isn't told apart: it waits, as before.
        let mut p = surface(1280, 800, SCREEN);
        fill(&mut p, 400, 300, 480, 200, WHITE);
        assert!(!desktop(&p));
        // All of one colour but the corner: still one colour.
        let mut p = surface(1280, 800, SCREEN);
        fill(&mut p, 0, 0, 2, 2, WHITE);
        assert!(!desktop(&p));
        // Nothing to read.
        assert!(!desktop(&surface(2, 2, SCREEN)));
    }

    #[test]
    fn a_picture_without_it_is_not_xrdps_log() {
        // xrdp's plain background while it logs on, and a desktop of other colours.
        assert!(!log_window(&surface(1280, 800, SCREEN)));
        let mut p = surface(1280, 800, SCREEN);
        fill(&mut p, 0, 0, 1280, 30, DARK);
        fill(&mut p, 100, 100, 500, 400, GREY);
        assert!(!log_window(&p));
        // A window like it elsewhere.
        let mut p = surface(1280, 800, SCREEN);
        draw(&mut p, 50, 40, 400, 400, 18);
        assert!(!log_window(&p));
    }

    #[test]
    fn a_window_drawn_in_part_is_not_found_yet() {
        // xrdp 0.9 draws it over several bitmaps: the bottom not drawn yet.
        let mut whole = surface(1280, 800, SCREEN);
        draw(&mut whole, 10, 10, 400, 400, 18);
        let mut part = whole.clone();
        fill(&mut part, 0, 300, 1280, 500, SCREEN);
        assert!(!log_window(&part));
        // One line short somewhere, or the title bar missing.
        for (x, y, w, h) in [
            (10, 200, 1, 1),
            (408, 100, 1, 1),
            (200, 409, 1, 1),
            (11, 50, 1, 1),
        ] {
            let mut p = whole.clone();
            fill(&mut p, x, y, w, h, SCREEN);
            assert!(!log_window(&p), "a gap at {x}, {y}");
        }
        let mut p = whole.clone();
        fill(&mut p, 13, 13, 395, 18, GREY);
        assert!(!log_window(&p));
    }

    /// Drawn: the commonest whole tile under 95% of them.
    #[test]
    fn a_desktop_is_drawn_and_a_plain_screen_is_not() {
        // xrdp 0.10's screen while it logs on, 1366 × 768: 21 × 12 whole tiles, one with a pixel.
        assert!(!drawn((251, 252)));
        assert!(!drawn((240, 252)));
        assert!(drawn((239, 252)));
        assert!(drawn((10, 252)));
        assert!(!drawn((0, 0)), "no whole tile");
    }

    #[test]
    fn a_picture_at_the_edge_is_read_without_panic() {
        // Smaller than the place, a window running off the picture, and one pixel.
        assert!(!log_window(&surface(8, 8, SCREEN)));
        let mut p = surface(200, 150, SCREEN);
        draw(&mut p, 10, 10, 400, 400, 18);
        assert!(!log_window(&p));
        assert!(!log_window(&surface(1, 1, WHITE)));
    }
}
