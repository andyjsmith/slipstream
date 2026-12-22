//! Makes GNOME and Cinnamon draw faster on computers without a GPU. The session preloads this into their window managers
//! alone. Cinnamon's is a relative of GNOME's and shares its habits, and has more of its own (see `muffin.rs`).
//!
//! Mesa's software renderer has a fast path for plain copying and blending, which is nearly all a desktop does. Three
//! habits of GNOME's keep it from that path, and this changes them without changing the picture:
//!
//! - Every picture GNOME draws into has a depth and stencil buffer, though hardly anything uses it. Here it is attached
//!   only while depth or stencil testing is on.
//! - Mesa looks for texture coordinates that a shader puts together from single values, and overlooks those it uses
//!   just as they come. Here they are handed over in reverse order and turned around again, which counts.
//! - Every pixel is multiplied by a colour that comes with the corners of what is drawn, and is nearly always the same
//!   at all of them. Each of GNOME's programs gets a twin here that takes one colour for everything, for such cases.

#[cfg(target_os = "linux")]
mod gl;
#[cfg(target_os = "linux")]
#[macro_use]
mod muffin;
mod record;

/// Rewrites one of their shaders, or gives `None` for a text that does not look as expected.
#[cfg_attr(not(any(target_os = "linux", test)), allow(dead_code))]
fn rewrite(source: &str) -> Option<String> {
    // The second of each pair is Cinnamon, which writes for an older OpenGL.
    let vertex = ["#define varying out", "#define cogl_position_out gl_Position\n"].iter().any(|s| source.contains(s));
    if !vertex && !fragment(source) {
        return None;
    }
    let side = if vertex { "out" } else { "in" };
    let layers: Vec<usize> =
        (0..8).filter(|i| source.contains(&format!("#define cogl_tex_coord{i}_{side} _cogl_tex_coord[{i}]\n"))).collect();
    // This stands for every output there may be, eight in OpenGL ES, and the fast path takes only one.
    const ALL: &str = "#define cogl_color_out gl_FragColor\n";
    if layers.is_empty() && !source.contains(ALL) {
        return None;
    }
    // OpenGL ES reads pictures with low precision unless told otherwise, and the fast path does not convert.
    const PRECISION: &str = "precision highp float;\n";
    let mut text = source.replacen(PRECISION, &format!("{PRECISION}precision highp sampler2D;\n"), 1).replacen(ALL, "#define cogl_color_out gl_FragData[0]\n", 1);
    // Mesa would pack two pairs of coordinates into one, and then looks for the second under a wrong number. It leaves
    // apart what is sampled differently, and without multisampling this makes no other difference.
    let apart = |i: usize| if i % 2 == 1 && !source.contains("#version 100") { "centroid " } else { "" };
    for i in &layers {
        let line = format!("#define cogl_tex_coord{i}_{side} _cogl_tex_coord[{i}]\n");
        let new = if vertex {
            format!("{line}{}varying vec2 slip_coord{i};\n", apart(*i))
        } else {
            format!("{}varying vec2 slip_coord{i};\n#define cogl_tex_coord{i}_in vec4(slip_coord{i}.yx, _cogl_tex_coord[{i}].zw)\n", apart(*i))
        };
        text = text.replacen(&line, &new, 1);
    }
    if vertex {
        // The end of main(), once everything else has had its say.
        let end = text.rfind('}')?;
        let copies: String = layers.iter().map(|i| format!("  slip_coord{i} = _cogl_tex_coord[{i}].ts;\n")).collect();
        text.insert_str(end, &copies);
    }
    Some(text)
}

#[cfg_attr(not(any(target_os = "linux", test)), allow(dead_code))]
fn fragment(source: &str) -> bool {
    ["#define varying in", "#define cogl_color_out gl_Frag"].iter().any(|s| source.contains(s))
}

/// The twin of a fragment shader: its colour is a setting instead of coming with every pixel.
#[cfg_attr(not(any(target_os = "linux", test)), allow(dead_code))]
fn one_colour(source: &str) -> Option<String> {
    const COMES: &str = "varying vec4 _cogl_color;\n";
    (fragment(source) && source.contains(COMES))
        .then(|| source.replacen(COMES, "uniform vec4 slip_color;\n#define _cogl_color slip_color\n", 1))
}

#[cfg(test)]
mod tests {
    use super::{one_colour, rewrite};

    #[test]
    fn a_twin_only_for_fragments() {
        let text = "#define varying in\nvarying vec4 _cogl_color;\nvoid main () {}\n";
        assert!(one_colour(text).unwrap().contains("uniform vec4 slip_color;"));
        assert_eq!(one_colour(&text.replace("varying in", "varying out")), None);
    }

    #[test]
    fn both_sides_agree() {
        let vertex = "#define varying out\nvarying vec4 _cogl_tex_coord[1];\n#define cogl_tex_coord0_out _cogl_tex_coord[0]\nvoid\nmain ()\n{\n  cogl_vertex_hook ();\n}\n";
        let v = rewrite(vertex).unwrap();
        assert!(v.contains("varying vec2 slip_coord0;\n"));
        assert!(v.ends_with("  cogl_vertex_hook ();\n  slip_coord0 = _cogl_tex_coord[0].ts;\n}\n"));
        let fragment = "#define varying in\nvarying vec4 _cogl_tex_coord[2];\n#define cogl_tex_coord0_in _cogl_tex_coord[0]\n#define cogl_tex_coord1_in _cogl_tex_coord[1]\nvoid main () {}\n";
        let f = rewrite(fragment).unwrap();
        assert!(f.contains("centroid varying vec2 slip_coord1;\n#define cogl_tex_coord1_in vec4(slip_coord1.yx, _cogl_tex_coord[1].zw)\n"));
        // Cinnamon's
        let old = |s: &str, new: &str| s.replace("#define varying out\n", new).replace("#define varying in\n", new);
        assert!(rewrite(&old(vertex, "#define cogl_position_out gl_Position\n")).unwrap().contains("  slip_coord0 = "));
        assert!(rewrite(&old(fragment, "#define cogl_color_out gl_FragColor\n")).unwrap().contains("vec4(slip_coord1.yx"));
        assert_eq!(rewrite("#define varying in\nvoid main () {}\n"), None);
        assert_eq!(rewrite("void main () {}\n"), None);
    }
}
