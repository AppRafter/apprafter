// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The tray icon raster's own proofs (WI-895): the ARGB byte order read off
//! an explicit pixel, all six sizes' dimensions and buffer lengths, every
//! required mark distinct at the smallest size (none, `?`, paused, `1`,
//! `1?`, `9+`, `9+?`, and each digit), the emblem and its alpha preserved
//! wherever the badge does not sit, the plate/outline/glyph contrast held
//! over both a dark and a light external panel, and every invalid base
//! refused before anything renders — no panic, no overallocation.

use super::*;

/// One pixel of a rendered raster, RGBA.
fn px(raster: &[u8], size: u32, x: u32, y: u32) -> [u8; 4] {
    let i = ((y * size + x) * 4) as usize;
    [raster[i], raster[i + 1], raster[i + 2], raster[i + 3]]
}

/// Rec. 601-ish luma, good enough to tell a dark plate from light ink.
fn luma(pixel: [u8; 4]) -> u32 {
    (u32::from(pixel[0]) * 21 + u32::from(pixel[1]) * 72 + u32::from(pixel[2]) * 7) / 100
}

/// The raster composited over one opaque panel colour, straight alpha.
fn composite_over(raster: &[u8], panel: u8) -> Vec<u8> {
    raster
        .as_chunks::<4>()
        .0
        .iter()
        .flat_map(|p| {
            let a = u32::from(p[3]);
            [
                ((u32::from(p[0]) * a + u32::from(panel) * (255 - a) + 127) / 255) as u8,
                ((u32::from(p[1]) * a + u32::from(panel) * (255 - a) + 127) / 255) as u8,
                ((u32::from(p[2]) * a + u32::from(panel) * (255 - a) + 127) / 255) as u8,
                255,
            ]
        })
        .collect()
}

fn badge(count: Option<BadgeCount>, unknown: bool, paused: bool) -> Badge {
    Badge {
        count,
        unknown,
        paused,
    }
}

#[test]
fn argb_is_network_byte_order_from_an_explicit_pixel() {
    let source = [0x12, 0x34, 0x56, 0x78];
    let base = BaseImage::new(1, 1, &source).expect("valid base");
    let set = render(&base, &Badge::default());
    let icon = set.at(16).expect("16 rendered");
    // RGBA keeps the caller's own byte order.
    assert_eq!(px(icon.rgba(), 16, 0, 0), [0x12, 0x34, 0x56, 0x78]);
    // ARGB is the pixel's 0xAARRGGBB big-endian: alpha byte first.
    assert_eq!(px(&icon.argb(), 16, 0, 0), [0x78, 0x12, 0x34, 0x56]);
}

#[test]
fn six_sizes_with_valid_dimensions_and_buffers() {
    let red = [255, 0, 0, 255];
    let base = BaseImage::new(1, 1, &red).expect("valid base");
    let set = render(&base, &Badge::default());
    assert_eq!(set.iter().count(), SIZES.len());
    for (index, bitmap) in set.iter().enumerate() {
        let size = SIZES[index];
        assert_eq!(bitmap.size(), size);
        assert_eq!(bitmap.rgba().len(), (size * size * 4) as usize);
        assert_eq!(bitmap.argb().len(), (size * size * 4) as usize);
        // Channel order holds at every size: RGBA in, A-first ARGB out.
        assert_eq!(px(bitmap.rgba(), size, 0, 0), red);
        assert_eq!(px(&bitmap.argb(), size, 0, 0), [255, 255, 0, 0]);
    }
    assert!(set.at(13).is_none(), "only SIZES are rendered");
    assert!(set.at(48).is_some());
}

#[test]
fn emblem_and_alpha_preserved_wherever_the_badge_is_absent() {
    let emblem = [0, 200, 60, 128];
    let base = BaseImage::new(1, 1, &emblem).expect("valid base");
    // No badge: every pixel of every size is the emblem itself, alpha intact.
    for bitmap in render(&base, &Badge::default()).iter() {
        let size = bitmap.size();
        for y in 0..size {
            for x in 0..size {
                assert_eq!(px(bitmap.rgba(), size, x, y), emblem);
            }
        }
        assert_eq!(bitmap.argb()[0], 128, "ARGB leads with alpha");
    }
    // With a badge, the emblem outside the plate is untouched, alpha included.
    let marked_set = render(&base, &badge(None, true, false));
    let marked = marked_set.at(16).expect("16");
    assert_eq!(px(marked.rgba(), 16, 0, 0), emblem);
    assert_eq!(px(marked.rgba(), 16, 7, 7), emblem);
}

#[test]
fn every_required_badge_distinct_at_smallest_size() {
    let emblem = [0, 200, 60, 255];
    let base = BaseImage::new(1, 1, &emblem).expect("valid base");
    let cases: Vec<(&str, Badge)> = vec![
        ("none", Badge::default()),
        ("unknown", badge(None, true, false)),
        ("paused", badge(None, false, true)),
        ("1", badge(Some(BadgeCount::Exact(1)), false, false)),
        ("1?", badge(Some(BadgeCount::Exact(1)), true, false)),
        ("9+", badge(Some(BadgeCount::Many), false, false)),
        ("9+?", badge(Some(BadgeCount::Many), true, false)),
        ("0", badge(Some(BadgeCount::Exact(0)), false, false)),
    ];
    let rendered: Vec<Vec<u8>> = cases
        .iter()
        .map(|(_, b)| {
            render(&base, b)
                .at(16)
                .expect("16 rendered")
                .rgba()
                .to_vec()
        })
        .collect();
    for i in 0..cases.len() {
        for j in (i + 1)..cases.len() {
            assert_ne!(
                rendered[i], rendered[j],
                "{} and {} must render differently at 16 px",
                cases[i].0, cases[j].0
            );
        }
    }
    // The pairs the summary names, explicitly.
    assert_ne!(rendered[2], rendered[1], "paused differs from ?");
    assert_ne!(rendered[4], rendered[3], "1? differs from 1");
    assert_ne!(rendered[6], rendered[5], "9+? differs from 9+");
    assert_ne!(rendered[7], rendered[0], "the 0 badge differs from none");
}

#[test]
fn every_digit_renders_distinctly() {
    let emblem = [0, 200, 60, 255];
    let base = BaseImage::new(1, 1, &emblem).expect("valid base");
    let rendered: Vec<Vec<u8>> = (0..=9)
        .map(|n| {
            render(&base, &badge(Some(BadgeCount::Exact(n)), false, false))
                .at(16)
                .expect("16 rendered")
                .rgba()
                .to_vec()
        })
        .collect();
    for i in 0..rendered.len() {
        for j in (i + 1)..rendered.len() {
            assert_ne!(rendered[i], rendered[j], "digits {i} and {j} differ");
        }
    }
}

#[test]
fn the_paused_mark_hides_counts_and_unknown() {
    let emblem = [0, 200, 60, 255];
    let base = BaseImage::new(1, 1, &emblem).expect("valid base");
    let alone = render(&base, &badge(None, false, true));
    let crowded = render(&base, &badge(Some(BadgeCount::Exact(5)), true, true));
    for (a, b) in alone.iter().zip(crowded.iter()) {
        assert_eq!(a.rgba(), b.rgba(), "pause renders alone at {}", a.size());
    }
}

#[test]
fn badge_reads_against_dark_and_light_panels() {
    let emblem = [0, 200, 60, 128];
    let base = BaseImage::new(1, 1, &emblem).expect("valid base");

    // Unknown-only renders as an amber circular dot (no [?] glyph) at bottom-right.
    let dot_set = render(&base, &badge(None, true, false));
    let dot_icon = dot_set.at(16).expect("16 rendered");
    // 16 px dot: 6×6 bounding box at (9, 9)..(15, 15); rounded corner stays transparent/emblem.
    assert_eq!(px(dot_icon.rgba(), 16, 9, 9), emblem);
    let dot_ring = px(dot_icon.rgba(), 16, 11, 9);
    let dot_fill = px(dot_icon.rgba(), 16, 11, 11);
    assert_eq!(dot_ring[3], 255);
    assert_eq!(dot_fill[3], 255);
    for panel in [0u8, 255u8] {
        let panelled = composite_over(dot_icon.rgba(), panel);
        let ring = luma(px(&panelled, 16, 11, 9));
        let fill = luma(px(&panelled, 16, 11, 11));
        assert!(fill >= 140, "amber dot visible over {panel}: luma {fill}");
        assert!(ring <= 40, "dark dot ring over {panel}: luma {ring}");
        assert!(
            fill.abs_diff(ring) >= 120,
            "dot vs ring contrast over {panel}: {}",
            fill.abs_diff(ring)
        );
    }

    // Known count pill (`1` in dark ink on bright mint-teal pill at (6, 6)..(15, 15)).
    let count_set = render(&base, &badge(Some(BadgeCount::Exact(1)), false, false));
    let count_icon = count_set.at(16).expect("16 rendered");
    assert_eq!(px(count_icon.rgba(), 16, 6, 6), emblem);
    let pill_ink = px(count_icon.rgba(), 16, 10, 8);
    let pill_fill = px(count_icon.rgba(), 16, 9, 8);
    let pill_ring = px(count_icon.rgba(), 16, 10, 6);
    assert_eq!(pill_ink[3], 255);
    assert_eq!(pill_fill[3], 255);
    assert_eq!(pill_ring[3], 255);
    for panel in [0u8, 255u8] {
        let panelled = composite_over(count_icon.rgba(), panel);
        let ink = luma(px(&panelled, 16, 10, 8));
        let fill = luma(px(&panelled, 16, 9, 8));
        assert!(
            fill.abs_diff(ink) >= 120,
            "pill ink vs fill over {panel}: {} vs {fill}",
            ink
        );
    }

    // The emblem really composites — the panel shows through its 128 alpha —
    // while the badge above held its contrast on both panels.
    let over_black = composite_over(dot_icon.rgba(), 0);
    let over_white = composite_over(dot_icon.rgba(), 255);
    let emblem_black = px(&over_black, 16, 0, 0);
    let emblem_white = px(&over_white, 16, 0, 0);
    assert!(
        u32::from(emblem_white[1]).abs_diff(u32::from(emblem_black[1])) >= 100,
        "the emblem's alpha composites: {emblem_white:?} vs {emblem_black:?}"
    );
}

#[test]
fn nine_plus_query_fits_at_16px_without_clipping() {
    let emblem = [0, 200, 60, 255];
    let base = BaseImage::new(1, 1, &emblem).expect("valid base");
    let set = render(&base, &badge(Some(BadgeCount::Many), true, false));
    let icon = set.at(16).expect("16 rendered");
    // Rounded 13×9 amber pill anchored at (2, 6): rounded corner stays emblem, ring & glyphs crisp.
    assert_eq!(
        px(icon.rgba(), 16, 2, 6),
        emblem,
        "rounded pill corner stays emblem"
    );
    assert!(luma(px(icon.rgba(), 16, 6, 6)) <= 40, "pill top ring drawn");
    assert!(luma(px(icon.rgba(), 16, 6, 8)) <= 40, "9 ink drawn dark");
    assert!(
        luma(px(icon.rgba(), 16, 11, 10)) <= 40,
        "rightmost + ink drawn dark"
    );
    assert!(
        luma(px(icon.rgba(), 16, 9, 8)) >= 140,
        "amber fill drawn behind glyphs"
    );
    assert_eq!(
        px(icon.rgba(), 16, 15, 15),
        emblem,
        "the margin pixel stays emblem"
    );
}

#[test]
fn invalid_base_refused_before_any_render() {
    assert!(matches!(BaseImage::new(0, 4, &[]), Err(IconError::Empty)));
    assert!(matches!(BaseImage::new(4, 0, &[]), Err(IconError::Empty)));
    // Bound checked first: no 8193-wide buffer is ever demanded.
    assert!(matches!(
        BaseImage::new(8193, 1, &[]),
        Err(IconError::TooLarge)
    ));
    assert!(matches!(
        BaseImage::new(2, 2, &[0u8; 15]),
        Err(IconError::BufferLength {
            expected: 16,
            actual: 15
        })
    ));
    assert!(matches!(
        BaseImage::new(2, 2, &[0u8; 17]),
        Err(IconError::BufferLength {
            expected: 16,
            actual: 17
        })
    ));
    // The bound itself is accepted, with the exact buffer it names.
    let widest = vec![9u8; 8192 * 4];
    assert!(BaseImage::new(8192, 1, &widest).is_ok());
    // And a valid base still renders all six sizes after the refusals.
    let base = BaseImage::new(1, 1, &[1, 2, 3, 4]).expect("valid base");
    assert_eq!(render(&base, &Badge::default()).iter().count(), SIZES.len());
}
