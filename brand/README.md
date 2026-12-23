# The logo

| File | For |
| --- | --- |
| `logo.svg`, `logo-on-dark.svg` | The mark with the name, on light and on dark backgrounds |
| `logo-black.svg`, `logo-white.svg` | The same in one color |
| `mark.svg`, `mark-on-dark.svg`, `mark-black.svg`, `mark-white.svg` | The mark alone |
| `icon.svg`, `icon-small.svg`, `icon-mac.svg` | Icons for programs. The small one is for 32 pixels and less |

The name is set in [Sora](https://github.com/sora-xor/sora-font) SemiBold (weight 600), which is under the SIL Open Font License, with letters 3.5 % of the size closer together. It is stored as outlines, so nobody needs the font to see it.

The colors go from `#22c3f3` over `#2b7bff` to `#3b3fe0`, and on dark backgrounds from `#3fe0ff` over `#4c97ff` to `#7d84ff`. The text is `#10131c` or white.

The icons have a taller screen than the logo, as they have to fill a square.

After changing an icon, run `node packaging/icon.mjs`, which makes the pictures that the programs use.
