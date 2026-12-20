use super::*;

fn applied(decls: &[(&str, &str)]) -> Computed {
    let parent = Computed::root();
    let cx = ApplyCx { parent: &parent, viewport: [1280.0, 860.0] };
    let mut style = Computed::child_of(&parent);
    for (prop, value) in decls {
        assert!(style.apply(prop, value, &cx), "unsupported: {prop}: {value}");
    }
    style
}

#[test]
fn expands_shorthands_like_a_browser() {
    let s = applied(&[("padding", "0.6rem 1.25rem"), ("border", "1px solid rgba(88, 166, 255, 0.1)"), ("flex", "1"), ("margin", "0 auto")]);
    assert_eq!(s.padding, [Len::Px(9.6), Len::Px(20.0), Len::Px(9.6), Len::Px(20.0)]);
    assert_eq!(s.border(0), 1.0);
    assert_eq!((s.flex_grow, s.flex_shrink, s.flex_basis), (1.0, 1.0, Len::Px(0.0)));
    assert_eq!(s.margin[1], Len::Auto);
    let none = applied(&[("border", "none")]);
    assert_eq!(none.border(2), 0.0);
    let bottom = applied(&[("border", "none"), ("border-bottom", "2px solid transparent")]);
    assert_eq!((bottom.border(0), bottom.border(2)), (0.0, 2.0));
}

#[test]
fn line_heights_land_on_the_same_64ths_as_in_a_browser() {
    let height = |size: &str, line: &str| applied(&[("font-size", size), ("line-height", line)]).line_height_px();
    assert_eq!(height("0.85rem", "1.6"), 21.75);
    assert_eq!(height("0.9rem", "1.6"), 23.046875);
    assert_eq!(height("0.85rem", "1.45"), 19.703125);
    assert_eq!(height("0.8rem", "1.6"), 20.46875);
    assert_eq!(height("20px", "1.4"), 28.0);
}

#[test]
fn reads_svg_backgrounds_and_masks_from_data_urls() {
    let check = applied(&[
        ("background-image", "url(\"data:image/svg+xml,%3Csvg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 24 24'%3E%3Cpolyline points='20 6 9 17 4 12'/%3E%3C/svg%3E\"), linear-gradient(135deg, #58a6ff, #bc8cff)"),
        ("background-size", "12px 12px, cover"),
    ]);
    assert_eq!(check.background_svg.as_deref(), Some("<svg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 24 24'><polyline points='20 6 9 17 4 12'/></svg>"));
    assert_eq!(check.background_svg_size, Some([12.0, 12.0]));
    assert!(check.background_image.is_some());
    let mask = applied(&[("mask", "url(\"data:image/svg+xml;utf8,<svg viewBox='0 0 24 24' stroke='currentColor'><path d='M1 1h2'/></svg>\") center / contain no-repeat")]);
    assert_eq!(mask.mask_svg.as_deref(), Some("<svg viewBox='0 0 24 24' stroke='#fff'><path d='M1 1h2'/></svg>"));
    assert!(applied(&[("resize", "vertical")]).resize_vertical);
    assert!(applied(&[("-smd-center-text", "ink")]).centers_ink);
    assert!(!applied(&[("-smd-center-text", "line")]).centers_ink);
}

#[test]
fn code_shrinks_to_13px_only_below_the_default_font_size() {
    let code = |parent: &Computed| {
        let mut style = Computed::child_of(parent);
        apply_tag_defaults("code", &mut style);
        style.font_size
    };
    assert_eq!(code(&Computed::root()), 13.0);
    assert_eq!(code(&applied(&[("font-size", "0.85rem")])), 13.6);
    assert_eq!(code(&Computed::child_of(&applied(&[("font-size", "0.8rem")]))), 12.8);
}

#[test]
fn resolves_em_against_the_own_font_size() {
    let s = applied(&[("font-size", "0.8rem"), ("letter-spacing", "0.5em"), ("min-height", "1.4em")]);
    assert_eq!(s.font_size, 12.8);
    assert!((s.letter_spacing - 6.4).abs() < 0.001);
    assert!((s.min_height.px().unwrap() - 17.92).abs() < 0.001);
}

#[test]
fn reads_transitions_and_backgrounds() {
    let s = applied(&[
        ("transition", "border-color 0.3s cubic-bezier(0.4, 0, 0.2, 1), box-shadow 0.2s"),
        ("background", "linear-gradient(135deg, #58a6ff, #bc8cff)"),
    ]);
    assert_eq!(s.transition_for("border-color"), 0.3);
    assert_eq!(s.transition_for("box-shadow"), 0.2);
    assert_eq!(s.transition_for("color"), 0.0);
    assert!(s.background_image.is_some());
}
