// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The tray icon's pure raster (WI-895): an explicit RGBA base image — the
//! app's own default window emblem, handed in by the caller — plus the view
//! model's [`Badge`], rendered to every [`SIZES`] entry as RGBA and as KSNI's
//! ARGB in network byte order (each pixel's `0xAARRGGBB`, big-endian). No
//! PNG decoder, no font crate, no image crate, no filesystem, no session
//! bus, no clock, no new dependency: the digits, `+`, `?` and the pause bars
//! are this module's own 3×5 pixel rasters, scaled with the size, drawn on
//! a dark plate with a light outline so the mark reads against a dark or a
//! light external panel alike. The model's `9+` ceiling is what renders —
//! no panel-side "99+" is invented, and the ceiling's label still fits at
//! 16 px. `Badge::default()` draws nothing: the emblem is preserved
//! exactly, alpha included, and a mark that cannot fit a size is omitted at
//! that size rather than clipped or panicked. The base itself is validated
//! up front — non-zero, bounded dimensions, an exact 4-bytes-per-pixel
//! buffer — so a bad input is refused with an error, never a panic or an
//! overallocation. Presentation only: nothing here mounts, monitors or
//! draws to a screen, and no runtime wiring exists yet.

use crate::tray::model::{Badge, BadgeCount};

/// The KSNI icon sizes this module renders, smallest first.
pub const SIZES: [u32; 6] = [16, 22, 24, 32, 48, 64];

/// A base image's dimension bound: anything past it is refused before any
/// buffer is built, so no render is driven into an overallocation.
const MAX_DIMENSION: u32 = 8192;

/// The badge plate's own colours: a near-black fill, the outline and the
/// glyph full white. Against a light panel the plate itself contrasts;
/// against a dark one the outline does — and the white glyph reads on the
/// dark plate either way.
const PLATE: [u8; 4] = [18, 22, 30, 255];
const OUTLINE: [u8; 4] = [255, 255, 255, 255];
const INK: [u8; 4] = [255, 255, 255, 255];

/// Why a base image was refused — decided before any buffer is built.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IconError {
    /// A dimension is zero: there is no emblem to preserve.
    Empty,
    /// A dimension exceeds the bound: refused, never allocated.
    TooLarge,
    /// The RGBA buffer is not exactly width × height × 4 bytes.
    BufferLength {
        /// The exact length a valid buffer would have.
        expected: usize,
        /// The length that arrived.
        actual: usize,
    },
}

/// An explicit RGBA base image: the caller's emblem, borrowed — production
/// passes the app's own default window icon. Nothing is decoded or copied
/// here; the bytes are sampled as they are.
#[derive(Debug, Clone, Copy)]
pub struct BaseImage<'a> {
    width: u32,
    height: u32,
    rgba: &'a [u8],
}

impl<'a> BaseImage<'a> {
    /// Validates the base exactly — non-zero and bounded dimensions, an
    /// exact 4-bytes-per-pixel buffer — before anything renders.
    pub fn new(width: u32, height: u32, rgba: &'a [u8]) -> Result<Self, IconError> {
        if width == 0 || height == 0 {
            return Err(IconError::Empty);
        }
        if width > MAX_DIMENSION || height > MAX_DIMENSION {
            return Err(IconError::TooLarge);
        }
        // Bounded above by MAX_DIMENSION², so the multiply cannot overflow.
        let expected = width as usize * height as usize * 4;
        if rgba.len() != expected {
            return Err(IconError::BufferLength {
                expected,
                actual: rgba.len(),
            });
        }
        Ok(Self {
            width,
            height,
            rgba,
        })
    }

    /// One base pixel, RGBA. In range by construction: the samplers name
    /// `x < width` and `y < height`.
    fn pixel(&self, x: u32, y: u32) -> [u8; 4] {
        let i = (y as usize * self.width as usize + x as usize) * 4;
        [
            self.rgba[i],
            self.rgba[i + 1],
            self.rgba[i + 2],
            self.rgba[i + 3],
        ]
    }
}

/// One rendered size: the whole square, RGBA.
pub struct IconBitmap {
    size: u32,
    rgba: Vec<u8>,
}

impl IconBitmap {
    /// The square's side — one of [`SIZES`].
    pub fn size(&self) -> u32 {
        self.size
    }

    /// The raster, RGBA: four bytes per pixel, `size × size` pixels.
    pub fn rgba(&self) -> &[u8] {
        &self.rgba
    }

    /// The raster as KSNI's icon data: ARGB in network byte order — every
    /// pixel's `0xAARRGGBB` written big-endian, so the bytes are A, R, G, B.
    pub fn argb(&self) -> Vec<u8> {
        self.rgba
            .chunks_exact(4)
            .flat_map(|p| [p[3], p[0], p[1], p[2]])
            .collect()
    }
}

/// Every [`SIZES`] raster of one render, smallest first.
pub struct IconSet {
    bitmaps: Vec<IconBitmap>,
}

impl IconSet {
    /// The size's bitmap, if that size was rendered.
    pub fn at(&self, size: u32) -> Option<&IconBitmap> {
        self.bitmaps.iter().find(|b| b.size == size)
    }

    /// All rendered sizes, smallest first — always [`SIZES`]' length.
    pub fn iter(&self) -> impl Iterator<Item = &IconBitmap> {
        self.bitmaps.iter()
    }
}

/// The pure render: the emblem scaled to each of [`SIZES`], the [`Badge`]'s
/// marks over it. The base was validated at [`BaseImage::new`], so no input
/// reaching here can panic, clip or overallocate — the six sizes always
/// come back.
pub fn render(base: &BaseImage, badge: &Badge) -> IconSet {
    let glyphs = badge_glyphs(badge);
    IconSet {
        bitmaps: SIZES
            .iter()
            .map(|&size| {
                let mut canvas = Canvas::new(size);
                scale_emblem(&mut canvas, base);
                draw_badge(&mut canvas, &glyphs);
                IconBitmap {
                    size,
                    rgba: canvas.into_rgba(),
                }
            })
            .collect(),
    }
}

/// The one square raster being drawn: RGBA pixels in place, every write
/// bounds-checked, and no allocation past the size's own pixels.
struct Canvas {
    size: u32,
    pixels: Vec<[u8; 4]>,
}

impl Canvas {
    fn new(size: u32) -> Self {
        Self {
            size,
            pixels: vec![[0, 0, 0, 0]; size as usize * size as usize],
        }
    }

    /// Writes one pixel; out-of-range coordinates are dropped, never
    /// panicked — clipping is refused upstream, this is the last guard.
    fn put(&mut self, x: u32, y: u32, pixel: [u8; 4]) {
        if x < self.size && y < self.size {
            self.pixels[(y as usize * self.size as usize + x as usize)] = pixel;
        }
    }

    fn into_rgba(self) -> Vec<u8> {
        self.pixels
            .into_iter()
            .flat_map(|p| p.into_iter())
            .collect()
    }
}

/// The emblem scaled to the canvas by nearest-neighbour sampling — pure
/// integer arithmetic, each destination pixel the base pixel it names,
/// alpha copied verbatim so what the caller handed over survives whole.
fn scale_emblem(canvas: &mut Canvas, base: &BaseImage) {
    for y in 0..canvas.size {
        let sy = (y as u64 * base.height as u64 / canvas.size as u64) as u32;
        for x in 0..canvas.size {
            let sx = (x as u64 * base.width as u64 / canvas.size as u64) as u32;
            let pixel = base.pixel(sx, sy);
            canvas.put(x, y, pixel);
        }
    }
}

/// One badge glyph: the raster's own mark, no font.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Glyph {
    /// A decimal digit, 0–9.
    Digit(u8),
    /// The plus of the `9+` ceiling.
    Plus,
    /// The unknown mark.
    Query,
    /// The paused bars.
    Pause,
}

/// A glyph's 3×5 raster: five rows, each row's three bits naming its left,
/// centre and right pixel (bit 2 left). Fifteen bits per glyph — compact
/// and deterministic, with no font crate and nothing read from disk.
fn raster_of(glyph: Glyph) -> [u8; 5] {
    match glyph {
        Glyph::Digit(digit) => match digit {
            0 => [0b111, 0b101, 0b101, 0b101, 0b111],
            1 => [0b010, 0b110, 0b010, 0b010, 0b111],
            2 => [0b111, 0b001, 0b111, 0b100, 0b111],
            3 => [0b111, 0b001, 0b111, 0b001, 0b111],
            4 => [0b101, 0b101, 0b111, 0b001, 0b001],
            5 => [0b111, 0b100, 0b111, 0b001, 0b111],
            6 => [0b111, 0b100, 0b111, 0b101, 0b111],
            7 => [0b111, 0b001, 0b001, 0b001, 0b001],
            8 => [0b111, 0b101, 0b111, 0b101, 0b111],
            _ => [0b111, 0b101, 0b111, 0b001, 0b111],
        },
        Glyph::Plus => [0b000, 0b010, 0b111, 0b010, 0b000],
        Glyph::Query => [0b111, 0b001, 0b011, 0b000, 0b010],
        Glyph::Pause => [0b101, 0b101, 0b101, 0b101, 0b101],
    }
}

/// The badge's glyphs, the view model's own words made marks: the count —
/// digits or the model's `9+` ceiling, never a panel-side cap — then `?`
/// when a target is unknown. The paused mark shows alone, hiding counts:
/// the protected pause is exactly what the model says it is, and the raster
/// keeps that truth even for a hand-built [`Badge`].
fn badge_glyphs(badge: &Badge) -> Vec<Glyph> {
    if badge.paused {
        return vec![Glyph::Pause];
    }
    let mut glyphs = Vec::new();
    match badge.count {
        Some(BadgeCount::Exact(count)) => {
            for digit in count.to_string().chars() {
                glyphs.push(Glyph::Digit(digit as u8 - b'0'));
            }
        }
        Some(BadgeCount::Many) => {
            glyphs.push(Glyph::Digit(9));
            glyphs.push(Glyph::Plus);
        }
        None => {}
    }
    if badge.unknown {
        glyphs.push(Glyph::Query);
    }
    glyphs
}

/// The badge's plate and glyphs at the canvas' bottom-right corner, one
/// glyph-pixel (`scale`) of margin from the edges. The outline is the
/// plate's own border, a glyph-pixel thick, so the dark fill separates from
/// a dark panel too; fill and ink are fully opaque. Every write goes
/// through the bounds-checked [`Canvas::put`], and a plate that cannot fit
/// the size is omitted at that size outright — never clipped.
fn draw_badge(canvas: &mut Canvas, glyphs: &[Glyph]) {
    let size = canvas.size;
    if glyphs.is_empty() {
        return; // no badge, no plate: the emblem stands alone
    }
    let scale = (size / 16).max(1);
    let spacing = scale * glyphs.len().saturating_sub(1) as u32;
    let block_w = scale * 3 * glyphs.len() as u32 + spacing;
    let pad = scale;
    let border = scale;
    let plate_w = block_w + 2 * (pad + border);
    let plate_h = 5 * scale + 2 * (pad + border);
    let margin = scale;
    if plate_w > size || plate_h > size {
        return;
    }
    let x0 = size - margin - plate_w;
    let y0 = size - margin - plate_h;
    for y in y0..y0 + plate_h {
        for x in x0..x0 + plate_w {
            let edge = x < x0 + border
                || x >= x0 + plate_w - border
                || y < y0 + border
                || y >= y0 + plate_h - border;
            canvas.put(x, y, if edge { OUTLINE } else { PLATE });
        }
    }
    let mut x = x0 + border + pad;
    let y = y0 + border + pad;
    for glyph in glyphs {
        for (row, bits) in raster_of(*glyph).into_iter().enumerate() {
            for col in 0..3 {
                if bits & (4 >> col) != 0 {
                    for sy in 0..scale {
                        for sx in 0..scale {
                            canvas.put(x + col * scale + sx, y + row as u32 * scale + sy, INK);
                        }
                    }
                }
            }
        }
        x += 4 * scale;
    }
}

#[cfg(test)]
#[path = "icon_tests.rs"]
mod tests;
