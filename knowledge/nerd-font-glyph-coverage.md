---
type: reference
title: A fontconfig answer does not prove the shipped Nerd Font draws a glyph
description: nf-md-earbuds renders as fallback junk in the bar and panel, which is why the bar mark is drawn rather than typed
tags: [omarchy, fonts, icons]
status: stable
verified:
  - by: rendered each candidate in the live bar and panel, then screenshotted
    at: 2026-08-16
---

# What was tested

The theme font is `JetBrainsMono Nerd Font`
(`/usr/share/fonts/TTF/JetBrainsMonoNerdFont-Regular.ttf`). Three candidates
for this plugin were rendered. This command prints the charset that font file
declares, as hexadecimal codepoint ranges such as `20-7e a0-131`:

```
$ fc-query -f '%{charset}\n' /usr/share/fonts/TTF/JetBrainsMonoNerdFont-Regular.ttf
```

Its output for this font is not reproduced here.

| Glyph | Codepoint | Rendered |
|---|---|---|
| nf-md-check | U+F012C | correct check mark |
| nf-md-earbuds | U+F1085 | fallback junk, `LOG` in the bar and `JG` in the hero |
| nf-md-earbuds_off | U+F1086 | same |

# The lesson

**A fontconfig answer is not proof the glyph draws.** `fc-match
:charset=<cp>` prints the best match fontconfig finds, which says nothing
about whether that font covers the codepoint. `fc-query` prints the charset
fontconfig computes for one font file. This note does not record whether that
charset holds the earbuds codepoints. The only test that counts is rendering
it in the real bar and looking.

Both earbuds codepoints are in the Material Design Icons block, above
`nf-md-check`. In the 2026-08-16 test, the check mark drew correctly and
both earbuds glyphs rendered as fallback text. The test did not establish
why the earbuds glyphs failed to draw. So "it is an MDI glyph" says nothing
either.

# What the plugin does

The selected listening mode is marked with `nf-md-check`, which was measured
working. The bar and hero mark is drawn in `AirPodsIcon.qml` with
`QtQuick.Shapes`, the same choice the stock Tailscale plugin makes for its dot
grid, and for the same reason: a mark that cannot depend on what the active
theme's font happens to carry. Since 2026-08-20 it draws one of three product
outlines taken from the chapter nav on apple.com/airpods, picked from
`is_headset` and `is_pro_series`, and each outline is fitted to its measured ink
box because Apple's artboards sit the art low and leave uneven margin. They are
Apple's marks, not ours, and the README licence section says so.
