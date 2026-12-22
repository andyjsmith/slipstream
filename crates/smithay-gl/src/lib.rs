//! Makes COSMIC and niri draw faster on computers without a GPU. The session preloads this into the compositor alone.
//!
//! Both are built on Smithay. As with GNOME (see `slip-gnome-gl`), Mesa's software renderer has a fast path for plain
//! copying and blending, and small things keep Smithay from it:
//!
//! - Its window has a depth and stencil buffer that nothing uses. Here it gets one without.
//! - Its shaders use texture coordinates just as they come, which Mesa overlooks. Here they are handed over in reverse
//!   order and turned around again, which counts.
//! - They write their colour to what stands for all eight outputs OpenGL ES may have. Here it goes to the first only.

#[cfg(target_os = "linux")]
mod egl;

/// Rewrites one of Smithay's shaders, or gives `None` for a text that does not look as expected.
#[cfg_attr(not(any(target_os = "linux", test)), allow(dead_code))]
fn rewrite(source: &str) -> Option<String> {
    const COORDS: &str = "varying vec2 v_coords;\n";
    const TURNED: &str = "varying vec2 v_coords;\nvarying vec2 slip_coords;\n";
    if !source.contains("#version 100") {
        return None;
    }
    if source.contains("gl_Position") {
        // The end of main(), once everything else has had its say.
        let (start, end) = (source.find(COORDS)?, source.trim_end().strip_suffix('}')?);
        return Some(format!("{}{TURNED}{}    slip_coords = v_coords.yx;\n}}\n", &end[..start], &end[start + COORDS.len()..]));
    }
    if !source.contains("gl_FragColor") {
        return None;
    }
    let mut text = source.replace("gl_FragColor", "gl_FragData[0]");
    // More than one place in the picture means more than copying.
    if source.contains(COORDS) && source.matches("texture2D(").count() == 1 {
        text = text
            .replacen(COORDS, TURNED, 1)
            .replacen("texture2D(tex, v_coords)", "texture2D(tex, slip_coords.yx)", 1)
            // Otherwise it reads pictures with low precision, and the fast path does not convert.
            .replacen("precision highp float;\n", "precision highp float;\nprecision highp sampler2D;\n", 1);
    }
    Some(text)
}

#[cfg(test)]
mod tests {
    use super::rewrite;

    #[test]
    fn both_sides_agree() {
        let v = rewrite("#version 100\nvarying vec2 v_coords;\nvoid main() {\n    v_coords = a.xy;\n    gl_Position = b;\n}\n").unwrap();
        assert_eq!(
            v,
            "#version 100\nvarying vec2 v_coords;\nvarying vec2 slip_coords;\nvoid main() {\n    v_coords = a.xy;\n    gl_Position = b;\n    slip_coords = v_coords.yx;\n}\n"
        );
        let f = "#version 100\nprecision highp float;\nvarying vec2 v_coords;\nvoid main() {\n    vec4 color = texture2D(tex, v_coords);\n    gl_FragColor = color;\n}\n";
        let f = rewrite(f).unwrap();
        assert!(f.contains("varying vec2 slip_coords;\n") && f.contains("texture2D(tex, slip_coords.yx)") && f.contains("gl_FragData[0] = color;"));
        assert!(f.contains("precision highp sampler2D;\n") && !f.contains("gl_FragColor"));
    }

    #[test]
    fn leaves_the_rest() {
        assert_eq!(rewrite("#version 100\nvoid main() { gl_Position = b; }"), None);
        assert_eq!(rewrite("#version 300 es\nvarying vec2 v_coords;\nvoid main() { gl_Position = b; }"), None);
        // Blur reads around the place.
        let f = rewrite("#version 100\nvarying vec2 v_coords;\nvoid main() { gl_FragColor = texture2D(tex, v_coords) + texture2D(tex, v_coords - o); }").unwrap();
        assert!(!f.contains("slip_coords") && f.contains("gl_FragData[0]"));
        assert!(rewrite("#version 100\nuniform vec4 color;\nvoid main() { gl_FragColor = color; }").unwrap().contains("gl_FragData[0] = color"));
    }
}
