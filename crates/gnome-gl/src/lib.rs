//! Makes GNOME Shell draw faster on computers without a GPU. The session preloads this into `gnome-shell` alone.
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

/// Rewrites one of GNOME's shaders, or gives `None` for a text that does not look as expected.
#[cfg_attr(not(any(target_os = "linux", test)), allow(dead_code))]
fn rewrite(source: &str) -> Option<String> {
    let vertex = source.contains("#define varying out");
    if !vertex && !source.contains("#define varying in") {
        return None;
    }
    let side = if vertex { "out" } else { "in" };
    let layers: Vec<usize> =
        (0..8).filter(|i| source.contains(&format!("#define cogl_tex_coord{i}_{side} _cogl_tex_coord[{i}]\n"))).collect();
    if layers.is_empty() {
        return None;
    }
    let mut text = source.to_string();
    for i in &layers {
        let line = format!("#define cogl_tex_coord{i}_{side} _cogl_tex_coord[{i}]\n");
        let new = if vertex {
            format!("{line}varying vec2 slip_coord{i};\n")
        } else {
            format!("varying vec2 slip_coord{i};\n#define cogl_tex_coord{i}_in vec4(slip_coord{i}.yx, _cogl_tex_coord[{i}].zw)\n")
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

/// The twin of a fragment shader: its colour is a setting instead of coming with every pixel.
#[cfg_attr(not(any(target_os = "linux", test)), allow(dead_code))]
fn one_colour(source: &str) -> Option<String> {
    const COMES: &str = "varying vec4 _cogl_color;\n";
    (source.contains("#define varying in") && source.contains(COMES))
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
        assert!(f.contains("#define cogl_tex_coord1_in vec4(slip_coord1.yx, _cogl_tex_coord[1].zw)\n"));
        assert_eq!(rewrite("#define varying in\nvoid main () {}\n"), None);
        assert_eq!(rewrite("void main () {}\n"), None);
    }
}
