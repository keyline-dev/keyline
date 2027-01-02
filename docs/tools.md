# MCP tools reference

keyline-mcp exposes seven tools. This page lists each tool's inputs and the exact shape of its replies, and how the server is configured. What the fields of a scene mean is in the [scene format reference](scene.md); the ideas behind both are in [concepts.md](concepts.md). The `layer_add` tool description carries a compact version of the scene format for the agent.

- [Conventions](#conventions)
- [Replies](#replies): problem lines, markers, facts, drawn text, output files
- The tools: [`scene_create`](#scene_create) · [`asset_add`](#asset_add) · [`layer_add`](#layer_add) · [`layer_update`](#layer_update) · [`scene_describe`](#scene_describe) · [`render`](#render) · [`status`](#status)
- [Templates and variants](#templates-and-variants)
- [Output formats](#output-formats)
- [Server configuration](#server-configuration): flags, [rendering without an agent](#rendering-without-an-agent), data, fonts, ffmpeg
- [Security](#security) · [Limits](#limits) · [Errors](#errors)

| Tool | Does |
|---|---|
| [`scene_create`](#scene_create) | Starts a scene: sizes and background, or a template with its variables set |
| [`asset_add`](#asset_add) | Adds an image, video clip, sound or color look from a URL, a local path or base64 |
| [`layer_add`](#layer_add) | Adds layers, and shared styles, tokens and components |
| [`layer_update`](#layer_update) | Changes, deletes or detaches layers, styles and components; changes tokens |
| [`scene_describe`](#scene_describe) | Checks the design at every size, or lists every layer's box |
| [`render`](#render) | Writes image, animation or video files per size, a still of a moment, or one variant per row of variables |
| [`status`](#status) | Says which version of keyline is running, and whether it finds ffmpeg |

## Conventions

- **Scenes are addressed by id.** `sceneId` comes from `scene_create`: its `name`, or a generated id. Each design and its renders live in a folder of the [workspace](#workspace); assets in the [data directory](#data-directory).
- **Batches are atomic.** A tool that takes a list applies all of it or none of it.
- **Every change bumps the scene's version**, shown in replies as `v3`.
- **Defaults are omitted** in both directions: leave a field out to get its default.
- **Unknown arguments are refused**, like unknown scene fields, so a misspelled one is never silently ignored.
- **Replies are compact text, not JSON.** Their parts are described once, under [Replies](#replies).
- **Errors are one line** that names what failed and how to fix it, and change nothing ([Errors](#errors)).
- **Annotations tell the client what a tool does**: each has a `title`; only `scene_describe` and `status` are read-only, and only `layer_update` is destructive (a deleted layer can't be brought back).

## Replies

### Versions and ids

A mutation's first line names what it did, the ids it touched and the new version: `added headline,cta v2`, `changed cta v3`, `photo 864×530 v1`. It never echoes the scene.

### Problem lines

An edit's reply (`scene_create` from a template, `layer_add`, `layer_update`) ends its first line with `ok`, or is followed by one line per problem at each size. `scene_describe` gives the same lines on request. A problem line is the size id, the layer's line, and its markers. Its numbers are px at that size, unlike the fields, which are master px that a size's `scale` multiplies (a fix that names a field gives the field's value):

```text
sky headline text 24,360 384×70 29px 2L !clipped by canvas: right 108px
```

A text whose id the server made up (`text7`) is also named by its first words, in quotes: `sky text7 "TODAY" text …`. A contrast advisory, or a clipped shadow, that the same layer has at several sizes comes once, after the other lines, naming the sizes (`all` when every size has it), with the worst ratio and without the box, which differs per size:

```text
all text2 "Thu 14" warn contrast 2.9:1 (WCAG 4.5)
portrait,square toast warn shadow clipped by card
```

A **layer line** is `id type x,y w×h`, in px at that size, then:

- **text:** the font size drawn, `(max N, side)` when it shrank to fit, with the side that kept it from being bigger (`width` for a word too wide, `height`, or `maxLines`), and `2L` for the number of lines
- **image** and **video:** the fit, `crop N%w` / `N%h` for how much is cut, then `left`/`right` (`top`/`bottom`) when a cover crop takes two-thirds or more of it from that side (from `focus`), and `upscaled N×` when it's enlarged past its pixels
- **adaptive layouts:** `→ row` for the direction a stack chose, or `→ <id>` for the child a `firstFit` drew, then why it passed over its first option when it did: `→ short (long: 4L > maxLines 3)`: what disqualified it (or `shrinks to 48px`, `cut`, `overflows`, and `needs W×H` only when nothing inside it is wrong but it is bigger than the box), a text inside it named by id, the option itself not named twice. The `firstFit`'s line also comes with the problem lines whenever what it drew has a problem, since its choice may be the cause
- `rot N°` for a rotated layer
- **with `full`, motion:** in the layer's own clock (a shot's layers count from the shot's start), `shot 2–3.5s` on a shot's frame, `enter fade-up 0.4–1s`, each track's properties and time (`count 1.4–3s`, `×3` for repeats, `×∞` forever), `exit fade 7–7.6s` or `exit fade at the end`

### Markers

| Marker | Kind | Means |
|---|---|---|
| `!truncated needs W×H (one line: W wide)` | defect | Text doesn't fit its box, even at its smallest allowed size (cut with an ellipsis, or spilling out); it needs a box of W×H (px at that size), or W wide on one line |
| `!truncated at maxLines N` | defect | Text was cut at its `maxLines`; allow more lines or widen the box. Without a height it adds `(a height lets it shrink instead)`: with one, text shrinks to fit before it's cut |
| `!breaks "<word>" (needs W wide)` | defect | A word is wider than its text box, so a line breaks inside it ("Winsto" / "n"); the box needs W px |
| `!overflow needs W×H` | defect | A stack's or grid's children don't fit it even at their smallest; it needs W×H. The children it pushes out aren't listed one by one, nor the breaks and overlaps inside it, which follow from its size. When a sibling with `flexGrow` and a set size along the stack grew past that size, the line names it: `(photoBox grows past its width 52%: flexGrow 1)` |
| `!clipped by <frame or canvas>: <side> <px>` | defect | Part of the layer falls outside what shows; for text, its letters too, where they reach past its box (tall caps at a tight `lineHeight` in a frame that clips). It names the edge that cuts: the canvas or the clipping frame whose side it is. A frame that sizes to its content (no width or height, or `hug`) gets it too when it runs past what shows, since its content is lost; the text inside it, cut by the same edge, isn't listed again. A rotated, scaled or moved layer is checked by the box around it as drawn. A layer whole at rest but cut by more than 2 px while it moves (a `pop` overshooting, a scale pulse) gets it with when, in its own clock: `!clipped by info: bottom 13px during enter pop 2.1–2.7s`; only a frame that clips counts, not the canvas (entrances fly in from outside), and not past an edge the layer already fills at rest (a photo zooming in its frame), unless that frame sizes to its content (a button pulsing in the row that hugs it) |
| `!hidden` | defect | The layer is entirely outside what shows |
| `!overlaps <ids>` | defect | Text ink overlaps other text |
| `!covered by <id> N%, …` | defect | An opaque layer drawn after the text (a filled frame, a shape, a photo; an outline with no fill, by its stroke only) covers this share of its ink. A layer made transparent at all, by its opacity, its fill's alpha or a parent's, doesn't count: a glow or tint is a choice, and `warn contrast` judges what it does to the text, or another text's highlight does (`name highlight 30%`); each one named once, the largest first |
| `!leader "<left…>" meets "<right>"` | defect | In a `leader` line, the text before the tab runs into the text after it |
| `!unsafe <side> <px>` | defect | Text's letters, as drawn (a rotation included), reach under the size's `safeArea`: how far past each edge they go, so one move fixes it (`!unsafe bottom 32px`) |
| `asset <id> !missing from the store` | defect | An asset the design uses has its file gone from the [data directory](#data-directory) (the folder cleaned, the scene moved to another machine), so the design fits but can't render; add it again with `asset_add`. Its own line, before the sizes' lines, since it isn't tied to a size |
| `warn contrast R:1 (WCAG N)` | advisory | Text contrast against what's behind it is below the WCAG level for its size, judged at the opacity the text reaches (a caption that fades in from 0 at its peak). Knockout text is judged by what shows through its letters against the frame around them |
| `warn shadow clipped by <frame>` | advisory | A frame that clips its content (`clipsContent`, on by default) cuts the layer's drop shadow; give it room (padding) or set `clipsContent: false` |
| `warn invisible (no visible fill or stroke)` | advisory | A shape, line or icon draws nothing: every fill and stroke is fully transparent (`rgba(…, 0)`, often meant as a fade) or missing (`fill: []` and no stroke). Frames and spacers aren't checked, and neither is a layer used as a mask, one with a `backdropBlur`, or one whose `color` animates |

Defects need fixing; advisories need judgment ([concepts](concepts.md#checks-defects-advisories-facts)). In a scene of [shots](scene.md#shots-and-transitions), every shot is checked, each with the layers around it.

### Facts line

The last line of an edit's reply (and of `scene_create` from a template, which is what `keyline-mcp render` prints first) states facts with no threshold, per size: the smallest text and any image drawn larger than its pixels.

```text
smallest text: instagram-portrait 28px (cta), sky 11.3px (cta); upscaled: instagram-portrait photo 1.5x
```

### Hint lines

After the facts, one line per text that writes a token as `$name` rather than [`{{name}}`](scene.md#tokens). The text is left as it is, since `$29` or `$USD` may be meant:

```text
hint: did you mean {{price}}? (cta says $price)
```

An edit adds one per style used as a markup tag whose fields a tag can't carry (a tag carries `color`, `fontWeight`, `fontStyle`, `fontSize`, `fontFamily`, `textDecoration` and `highlight`). A dropped `media` adds what to do instead: `; set per-size text in the layer's media`.

```text
hint: <accent> drops letterSpacing (a tag carries color, fontWeight, fontStyle, fontSize, fontFamily, textDecoration, highlight)
```

One per text with both a `color` and a different plain `fill`, since the fill paints the letters:

```text
hint: chip fill paints the letters (its color is unused); a box behind text is a frame with a fill
```

### Drawn-text lines

Under each size, `render` lists every text that wrapped, shrank or was cut, as actually drawn, so wording and line breaks can be checked without looking at the image, and the option each `firstFit` drew (with why it passed over its first, when it did):

```text
instagram-portrait /…/sfc5e3bbb5b/renders/instagram-portrait-v3.jpg quality 11
 head → long
 headline 72px: "Proven RESULTS for" / "Willowmere Families"
```

### Output files

`render` writes into the design's `renders/` folder (see [Workspace](#workspace)), one file per size, named from the size id and the scene version:

| File | For |
|---|---|
| `<size>-v<n>.<ext>` | A render: `png`, `jpg`, `webp`, `pdf`, `gif`, `mp4`, `webm` |
| `<size>-v<n>.anim.png` | An animated PNG |
| `<size>-v<n>.at<time>s.<ext>` | A still at `time` seconds |
| `<size>-v<n>.r<row>.<ext>` | One row of `rows` |

A file is drawn again only when something it shows or how it's made has changed: after an edit for one size, the other sizes are copied from the version before, and the reply reads the same either way. A file that was edited or deleted since is drawn again too. keyline remembers this until it stops.

## scene_create

| Input | Type | Default | Meaning |
|---|---|---|---|
| `name` | string | generated | The design's id and the name of its folder in the [workspace](#workspace): letters, digits, `-` and `_`. A name in use is refused |
| `sizes` | array | required, or the template's | Target [sizes](scene.md#sizes): a size object, a preset name, or `"WxH"` |
| `width`, `height` | number | the first size's | The master size, px |
| `background` | color | `#FFFFFF` | Canvas color |
| `duration`, `fps`, `loop` | number, number, boolean | a still, 30, false | [Scene timing](scene.md#scene-timing) |
| `url` | string | | A [template](#templates-and-variants) at a public http(s) URL |
| `path` | string | | Or a template file in a [workspace](#workspace) folder |
| `tokens` | object | | The template's variables to set, `{name: value}` |

Reply: the new scene's id and version, and its folder (under the home folder written `~/…`). From a template, also its variables, then `ok` or [problem lines](#problem-lines), so a value that doesn't fit shows at once. When ffmpeg can't be found (and motion is on), a second line says so up front, with how to install it on this system, so the agent doesn't plan a video it can't make:

```text
summer-sale v0 in ~/keyline/summer-sale tokens: accent, headline, price ok
```

```text
sfc5e3bbb5b v0 in ~/keyline/sfc5e3bbb5b
video off: no ffmpeg; install it (brew install ffmpeg) or pass --ffmpeg <path>; apng, gif work
```

## asset_add

| Input | Type | Default | Meaning |
|---|---|---|---|
| `sceneId` | string, required | | The scene |
| `url` | string | | Public http(s) URL of a PNG, JPEG, SVG, video clip, sound or `.cube` color look, or a `data:` URL (an inline SVG) |
| `path` | string | | Or a local file in a [workspace](#workspace) folder, which its description names |
| `base64` | string | | Or a still image's bytes, base64. They pass through the model, so keep this for small files |
| `id` | string | generated | The id layers use to refer to it; an existing id is replaced |

Give exactly one of `url`, `path` or `base64`. Video clips (MP4, MOV, WebM…) and sounds (MP3, M4A, WAV…, for a [soundtrack](scene.md#soundtrack)) need [ffmpeg](#ffmpeg) and can't come as base64. SVGs are rasterized at their drawn size, so they stay sharp. An image an SVG links to by path or URL isn't loaded; put it inside the SVG as a `data:` URL. A `.cube` file is a color look for a [`filter`'s `lut`](scene.md#filters).

Reply: the asset's id, its intrinsic size and the scene version; for a clip, also its length, frame rate and `sound` when it has any; for a sound, `sound` and its length; for a color look, `lut`.

```text
photo 864×530 v1
beach 1920×1080 12.5s 30fps sound v2
song sound 184.3s v3
teal-orange lut v4
```

When a URL's server can't be reached or fails and a [copy kept from before](#data-directory) stands in, a second line says which URL and why; `scene_create` says the same for a template and each of its files:

```text
photo 864×530 v1
note: can't fetch https://example.com/photo.jpg: HTTP 503 Service Unavailable; used the copy kept from before, which may be out of date
```

## layer_add

| Input | Type | Default | Meaning |
|---|---|---|---|
| `sceneId` | string, required | | The scene |
| `layers` | array, required | | [Layer](scene.md#layers) objects, added on top in order. A layer with `parent` goes inside that frame; with `index`, at that place among its parent's (or the scene's) layers, from 0 at the bottom or first in a stack |
| `styles` | object | | [Styles](scene.md#styles) to add or replace: `{name: {fields}}` |
| `tokens` | object | | [Tokens](scene.md#tokens) to add or replace: `{name: value}` |
| `components` | object | | [Components](scene.md#components) to add or replace |

Reply: `added`, the ids of the new top-level layers and the version; then `ok` on the same line, or [problem lines](#problem-lines); then the [facts line](#facts-line). The agent needs no `scene_describe` call after an edit.

```text
added headline,cta v1 ok
smallest text: instagram-portrait 40px (cta), 1200x628 40px (cta)
```

```text
added photo,headline,cta v2
instagram-portrait cta text 60,1180 300×60 28px (max 48, height) warn contrast 1.2:1 (WCAG 3)
sky headline text 24,360 384×70 29px 2L !clipped by canvas: right 108px
1200x628 headline text 60,900 960×174 72px 2L !hidden
smallest text: instagram-portrait 28px (cta), sky 11.3px (cta), 1200x628 28px (cta); upscaled: instagram-portrait photo 1.5x
```

## layer_update

| Input | Type | Default | Meaning |
|---|---|---|---|
| `sceneId` | string, required | | The scene |
| `ops` | array, required | | Changes, applied in order, all or none |
| `tokens` | object | | Tokens to change: every field bound to one follows it |

Each op has a `target` and exactly one action:

| Target | Picks |
|---|---|
| `{"id": "cta"}` | One layer |
| `{"role": "price"}` | Every layer with that role |
| `{"style": "title"}` | A named style; `set` creates or changes it, so every layer using it follows |
| `{"component": "card"}` | A component's tree; every instance follows |
| `{"component": "card", "role": "name"}` | One layer inside a component's tree |
| `{"scene": true}` | The scene itself; `set` takes `background`, `sizes`, `width`, `height`, `duration`, `fps`, `loop`, `audio` ([soundtrack](scene.md#soundtrack)) |

| Action | Does |
|---|---|
| `"set": {fields}` | Merges the fields in; `null` resets a field to its default |
| `"set": {"children": [layers]}` | With an `{id}` target of a frame: replaces its children, checked and given ids as `layer_add` does; `null` empties it |
| `"set": {"parent": "bg", "index": 0}` | With an `{id}` target: moves the layer into frame `bg` (`null`: the scene's top level), at `index` from the bottom (0) up; either alone works, `index` alone moving it within its own parent. Other fields in the same `set` apply too |
| `"delete": true` | Removes the target (and a layer's children) |
| `"detach": true` | With an `{id}` target of a `use` layer: turns its instances into plain layers that no longer follow the component |

Reply: like `layer_add`, starting with `changed` and the ids of every layer changed or deleted, then any tokens changed, as `{{name}}`.

```text
changed cta v3
sky headline text 24,360 384×70 29px 2L !clipped by canvas: right 108px
smallest text: instagram-portrait 48px (cta), sky 19px (cta)
```

## scene_describe

| Input | Type | Default | Meaning |
|---|---|---|---|
| `sceneId` | string, required | | The scene |
| `size` | string | all sizes | One size id |
| `full` | boolean | false | Every layer's box, not just the problems |
| `view` | string | | An image asset's id: returns that photo, 512 px wide, with rulers and faint lines at each tenth of its width and height, the units [`subject`](scene.md#image) takes. The way to see what's in a photo, and where, before framing it |

Reply: `ok`, or one [problem line](#problem-lines) per problem. With `full`, the assets (a clip with its length and `sound`), then each size and every [layer line](#problem-lines) at it, indented by nesting:

```text
assets photo 864×530
instagram-portrait 1080×1350
 photo image 0,0 1080×810 cover shows 708×530 from 78,0 of 864×530 upscaled 1.5x
 headline text 60,900 960×174 72px 2L
 cta text 60,1180 600×60 48px
 empty y 1240–1350 (8%)
```

An image drawn with `cover` says which region of the photo is in its box, in the photo's own pixels: `shows 708×530 from 78,0 of 864×530`, so the agent, which knows what's in its photo, can tell what's in view. That's a description, not a verdict: a crop is the design's choice. The last line per size is its tallest band with no text, image, video or icon in it (a photo filling the canvas is the background): `empty y 1240–1350 (8%)`.

## render

| Input | Type | Default | Meaning |
|---|---|---|---|
| `sceneId` | string, required | | The scene |
| `sizes` | array of strings | all sizes | Size ids to render |
| `format` | `png` \| `jpeg` \| `webp` \| `pdf` \| `apng` \| `gif` \| `mp4` \| `webm` | `png` | See [Output formats](#output-formats) |
| `quality` | 0–100 | 90 | JPEG, WebP, MP4 and WebM quality |
| `maxKB` | number | | File-size cap: JPEG and WebP lower their quality, PDF its photos' quality (90, 75, 60, 45, 30), APNG and GIF their frame rate, until the file fits. MP4 and WebM try up to three more encodes, each measured, aiming just under the cap (85–100% of it): libx264 and VP9 at a lower quality, a hardware encoder at a bitrate, and when that still doesn't fit (some ignore a low bitrate), libx264 at a lower quality. They keep the largest that fits, else the smallest, with `!too-big` |
| `preview` | boolean | false | Also returns one small image of all sizes side by side |
| `time` | number | | Seconds into a moving scene: a still at that moment |
| `muted` | boolean | false | `true` leaves all sound out of `mp4` and `webm`: the soundtrack and every clip's (a clip's own `muted` leaves out one) |
| `rows` | array of objects | | [Variants](#templates-and-variants): one render per row of token values |

A call that carries a `progressToken` gets MCP progress notifications, at most one a second and none for a quick render: `progress` is the files done (a moving format's advances with its frames) and `total` the files asked for. Cancelling the call stops the drawing and ffmpeg; files already finished stay.

Reply: per size, the size id, the file's path ([Output files](#output-files)) and, in parentheses, what the file holds, then its layout as drawn (as [`scene_describe` with `full`](#scene_describe), a line per layer with any defect on it, the region of each photo drawn and the largest empty band), then its [drawn-text lines](#drawn-text-lines). The layout is the agent's eyes: it judges the design from it rather than by opening the files.

```text
wide /…/s1a2b3c4d5/renders/wide-v3.png (1200×628, 212 KB)
wide /…/s1a2b3c4d5/renders/wide-v3.gif (1200×628, 2s, 60 frames at 30 fps, plays once, 1840 KB)
wide /…/s1a2b3c4d5/renders/wide-v3.mp4 (1200×628, 2s, 60 frames at 30 fps, with sound, 610 KB) quality 90
wide /…/s1a2b3c4d5/renders/wide-v4.mp4 (1200×628, 9s, 270 frames at 30 fps, with sound, music at 20% 2.5–4.5 6–8.5s, 2210 KB) quality 90
a4-portrait /…/s1a2b3c4d5/renders/a4-portrait-v3.pdf (595×842 pt, images ≥ 212 dpi, 1840 KB)
fonts: Bricolage Grotesque 800, Inter 400/600
```

A still or PDF of a moving scene says which moment it shows, before its size: `at rest, shot s1` (or `at 2.5s, shot s2` with `time`). A PDF embeds its photos at most at 300 dpi of their drawn size, opaque ones as JPEG at `quality` (90 by default). A PDF gives its page in points (a print preset's, such as A4's 595×842, or 1 pt per px) and the lowest resolution of its photos on that page. The last line names the fonts the texts are drawn in, once per render: each family with its weights, `900→700` when the family has no face for a weight and a nearer one is drawn, `(fallback)` when the family has no face at all.

A moving format gives its length, frame count and frame rate; GIF and APNG also say whether they loop (`loops`) or stop on their last frame (`plays once`), from the scene's `loop`; MP4 and WebM say `with sound` when they carry any, then when each [track](scene.md#soundtrack) drops under speech and to what share of its level (`music at 20% 2.5–4.5 6–8.5s`, the first 8 stretches; with several tracks, each by its asset), any clip or track that plays none of its `speech` (`none of dana's speech is played`), and any track that starts too late to play (`whoosh isn't heard`); `last shot held 0.4s` means the scene's `duration` outlasts its shots and the last one holds. An agent opening an animated file sees only its first frame, so these facts are how it checks one. With `maxKB`, `quality N` follows when the quality was lowered (a lowered frame rate shows in the facts), or `!too-big` when even the lowest setting doesn't fit. MP4 and WebM always say how they were encoded, with any encoder: `quality N` (1–100, default 90, lower when `maxKB` needed it), or `bitrate Nk` when a hardware encoder needed a lower one for `maxKB`. With `rows`, each line starts with `r<row>`. With `preview`, the reply also carries the preview as an image of what was rendered, each row no wider than 2000 px: the sizes side by side, a row per row of tokens (up to 6); or, for a moving format (APNG, GIF, MP4, WebM), a row per size of up to 6 moments through it (from the first row of tokens): each shot's middle, the last frame when the scene loops or a layer leaves (its seam), then the middle of each entrance and keyframe track (or where it's biggest when it grows: a `pop`'s overshoot, a pulse), earliest first, then even steps, none within a quarter second of another; named in a last line, with each shot's time for a scene of shots (`preview at 1 2.7 4.2 5.3 6.9 7.97s · shots 0–2 2–3.5 3.5–8`).

## status

No inputs.

Reply: the version of keyline that's running, then the [ffmpeg](#ffmpeg) it uses and where that is. ffmpeg is run to check that it works; when it's missing or broken, the reply says how to install it:

```text
keyline 0.11.0, ffmpeg 7.1.1 (/opt/homebrew/bin/ffmpeg)
```

```text
keyline 0.11.0, no working ffmpeg: video needs ffmpeg: install it (brew install ffmpeg) or pass --ffmpeg <path>; stills, apng and gif work without it
```

## Templates and variants

A template is a scene file ([its format](scene.md#template-files)) that `scene_create` loads by `url` or `path`, the same way `asset_add` loads an image. Its images are added as assets, `tokens` sets its variables, and any other `scene_create` input (`sizes`, `background` …) replaces the template's. The design has no tie to the template, which stays wherever it came from; one loaded by `url` is kept like [any file added by URL](#data-directory). A token named in `tokens` that the template doesn't have is an error that lists the ones it has.

`render` with `rows` makes variants: each row of token values is applied as `layer_update` with those `tokens` would, to a copy, and rendered, so a row changes every field bound to its tokens, sentences and image assets included; the saved scene doesn't change. A key that isn't one of the scene's tokens is an error naming the row and the tokens there are. `preview` shows the first row.

```json
{"sceneId": "s5b0a42a5e", "rows": [{"headline": "Fall", "price": "$19"}, {"headline": "Winter", "price": "$24"}]}
```

## Output formats

| Format | What it is |
|---|---|
| `png`, `jpeg`, `webp` | A still per size. A scene with motion is drawn at rest, or at `time` |
| `pdf` | Vector, one page per size (1 px = 1 pt; `a4-portrait` makes an A4 page). Refuses scenes with video |
| `apng` | Animated PNG: lossless, fully transparent, plays in browsers |
| `gif` | Animated GIF: plays everywhere, including email and chat, in 256 colors per frame |
| `mp4` | H.264 video, plays everywhere. Needs [ffmpeg](#ffmpeg) |
| `webm` | VP9 video. Needs [ffmpeg](#ffmpeg) |

The animated and video formats need a scene that moves (a `duration`, or shots); `time` can't be combined with them. Frames are drawn in memory, several at once, and APNG and GIF frames store only the part that changed. MP4 encodes on the GPU when ffmpeg has a hardware encoder that works on the machine (VideoToolbox on macOS; NVENC, Quick Sync or AMF elsewhere), else with `libx264`; `--encoder` picks one. The scene's [soundtrack](scene.md#soundtrack) and the clips' own sound come along, mixed, AAC in MP4 and Opus in WebM, unless `muted` is `true`.

## Server configuration

### Command-line flags

Every setting is a flag; each takes its value after a space or as `--flag=value`.

| Flag | Default | Does |
|---|---|---|
| `--folder <folder>...` | `~/keyline` | The [workspace](#workspace): every folder up to the next flag, and repeatable |
| `--no-motion[=true\|false]` | motion on | Leaves motion out of the tools: `duration`, `fps`, `loop`, `time`, `muted`, video, shots and the motion fields. Fewer tokens per turn, for stills-only use |
| `--data <folder>` | `~/.keyline-mcp` | The [data directory](#data-directory) |
| `--fonts <folder>` | none | An extra folder of `.ttf` and `.otf` fonts (repeatable) |
| `--renderer gpu\|cpu` | `gpu` | `gpu` renders on the GPU and falls back to the CPU; `cpu` always uses the CPU |
| `--ffmpeg <path>` | `ffmpeg` on the PATH | The ffmpeg program; ffprobe is looked for next to it, else on the PATH |
| `--encoder <name>` | `auto` | H.264 encoder: `auto` (a GPU encoder that works, else `libx264`), `software`, or an ffmpeg encoder name |
| `--jobs <n>` | one per core | Files, video frames and previews drawn at once, by all renders together. Fewer leaves cores for other programs and lowers peak memory; ffmpeg's encoder picks its own threads |
| `--photo-cache <MB>` | `512` | Memory for decoded images, shared by every render, preview and check, so a photo is decoded once; the least recently used go first. A 12-megapixel photo takes 15 MB for the smaller copies it's shrunk from, and 46 MB more when its pixels aren't in a file (below). One not drawn for ten minutes is let go. The GPU keeps its own copies. An image bigger than the whole cache is drawn but not kept, and `0` keeps none |
| `--photo-cache-dir <folder>` | `photos/` in the data folder | Where the pixels of decoded images of 1 MB or more are kept in files, so a photo isn't decoded again after a restart, and every keyline process given the same folder shares one copy in memory. A 12-megapixel photo's file is 46 MB. Smaller images, such as icons and color looks, stay in memory, and so do all of them when the folder can't be written to. Only your own user can read the files |
| `--photo-cache-disk <MB>` | `2048` | Disk for those files; past it, `--photo-cache-policy` says which are deleted. `0` keeps no files |
| `--photo-cache-idle <days>` | `7` | Files unused for this long are deleted, by the next keyline to add a file or start using the folder |
| `--photo-cache-policy lru\|tiny-lfu` | `lru` | `lru` deletes the files used longest ago. `tiny-lfu` deletes those used least often, new ones included, which suits a few photos used all the time among many used once |
| `--photo-cache-stats` | off | After each tool call that used the cache, prints to standard error what it did since the start (hits, decodes, files mapped and deleted, times) and holds now. Never in a reply |
| `--telemetry <setting>` | off | Counts and timings of renders, edits, corrected input and failed calls, never anything from a design; every field is in [PRIVACY.md](../PRIVACY.md#telemetry-off-unless-you-turn-it-on). See [Telemetry](#telemetry) |
| `--telemetry-header-file <path>` | none | A file with one header for the telemetry server, such as `Authorization: Bearer <token>`, so the secret isn't in the arguments |
| `--max-megapixels <n>` | `150` | The biggest canvas a size may have; an A0 poster at 300 dpi is 139. `0`: no limit |
| `--max-rows <n>` | `1000` | The most `rows` one render may have. `0`: no limit |
| `--timeout <s>` | `3600` | The longest one render may take; then it stops, ffmpeg with it, and the files already finished stay. `0`: no limit |
| `-h`, `--help` | | Prints the flags |

An MCP client passes them in `args`:

```json
{"mcpServers": {"keyline": {"command": "keyline-mcp", "args": ["--data", "/srv/keyline", "--folder", "/srv/designs", "/srv/brand"]}}}
```

### Telemetry

Off unless `--telemetry` says where the records go. They hold only numbers and words from fixed lists; [PRIVACY.md](../PRIVACY.md#telemetry-off-unless-you-turn-it-on) lists every field, with an example.

| Value | Does |
|---|---|
| `off` | The default: nothing is recorded |
| `show` | Prints each record to standard error and sends nothing |
| `file:<path>` | Adds each record to a file, one per line. At 10 MB the file is renamed to `<path>.1`, replacing the one before |
| `https://…` | Sends records to your own server: any that takes [OTLP](https://opentelemetry.io/docs/specs/otlp/) logs over HTTP as JSON, such as an OpenTelemetry Collector. They're posted to `<address>/v1/logs`. `http://` works for localhost only |
| `on` | Sends records to keyline's own server. This version has no address for it, so this is an error |

```json
{"mcpServers": {"keyline": {"command": "keyline-mcp", "args": ["--telemetry", "https://otel.example.com", "--telemetry-header-file", "/etc/keyline/otel-header"]}}}
```

Records are sent in the background, in batches of up to 50 or every 5 seconds, so a slow or missing server never holds up a call or changes a reply. A batch the server is too busy for, or that gets no answer, is tried once more and then dropped; with more than 1,000 records waiting, the oldest go. A redirect counts as a failure and isn't followed. The first failure prints one line to standard error. When keyline stops, what's left gets a second to leave.

The environment variable `DO_NOT_TRACK=1` turns off `--telemetry on`, but not an address or file you give yourself.

### Rendering without an agent

`keyline-mcp render <scene.json>` loads a scene file the way `scene_create` loads a [template](#templates-and-variants), renders it like the `render` tool, and writes the files into a folder, keeping nothing in the data directory, for scripts and CI:

```sh
keyline-mcp render campaign.json --out renders/ --size wide --rows rows.json --format webp
```

| Flag | Default | Does |
|---|---|---|
| `--out <folder>` | the current folder | Where the files go, named by size id (`<size>-v<n>.<ext>`): give each scene its own folder |
| `--size <id>` | every size | A size to draw (repeatable) |
| `--rows <rows.json>` | none | A JSON list of token values, `[{"headline": "Sale"}, …]`: one render per row, as the tool's `rows` |
| `--format <format>` | `png` | As the tool's `format` |
| `--time <s>` | none | A still of that moment of an animated scene, as the tool's `time`; the file is named `<size>-v<n>.at<s>s.<ext>` |
| `--quality <1-100>` | the format's | As the tool's `quality` |
| `--max-kb <n>` | none | As the tool's `maxKB` (`--maxKB` works too) |
| `--pages` | off | With `--format pdf`: one file, `pages-v<n>.pdf`, with a page per size drawn, in the scene's order (or `--size`'s), its fonts embedded once; `--rows` writes one per row and `--max-kb` caps the whole file |
| `--preview` | off | Also writes `<scene>-preview.png`, as the tool's `preview`: every size, or with an animated `--format`, key moments of each size |
| `--check` | off | Prints the problem, fact and hint lines and exits 1 on a `!` defect, without drawing or encoding anything: a check costs a layout, not a render (a video's encode included) |

The problem and fact lines cover only the sizes drawn (`--size`), and with `--rows`, each row's are tagged `r<n>`.

In GitHub Actions, the repo is an action that installs a release and runs this on every scene a glob matches, failing the job on a `!` defect:

```yaml
- uses: keyline-dev/keyline@v0
  with:
    scenes: campaigns/*.json   # each scene's files go to renders/<name>/
    args: --format webp        # any render flags
```

It may read files in the scene file's folder, and takes the server's flags too (`--folder`, `--data`, `--renderer`…). It prints the tool's reply, each problem line first, and exits 1 when any drawn size (of any row) has a `!` defect, so a broken design fails the job; `warn` advisories don't.

### Workspace

Each design has a folder of its own in the workspace, named by its id: its scene, saved after every edit, and its renders.

```text
~/keyline/
  summer-sale/
    hero.jpg                   files you put there, added by path
    summer-sale.keyline.json   the scene
    renders/                   what render writes
```

The workspace is the folders given with `--folder`, else `~/keyline`, created on start. New designs go in the first folder; the agent may read files by `path` in any of them, and keyline writes only in a design's folder. A design is found by id in any of them, so another session, or another app on the same workspace, continues it by name; an unknown id's error lists the designs there are. The Claude Code plugin passes the project folder (but not the home folder or `/`, which get `~/keyline`), so designs live with the project. Claude Desktop passes the folders picked in its settings, and `~/keyline` when there are none.

### Data directory

Assets are kept under `<data>/assets/` by content hash, and downloaded fonts under `<data>/fonts/`.

A file or template added by URL is kept there too, with a small record under `<data>/downloads/`, named by the URL's hash and never holding the URL itself, which may be a signed link. Adding the same URL again, in any design, asks its server whether the file changed (by its `ETag` or `Last-Modified`) and downloads it only if it did, or if the server gives neither. If the server can't be reached or fails (5xx), the kept copy is used. Any other error, such as 403, 404 or 410, is an error, and the URL's record is dropped. Deleting `downloads/` makes every URL new. `keyline-mcp render` neither reads nor writes these records.

With [telemetry](#telemetry) sent to a server, `<data>/telemetry-id` holds the install id, a random number; deleting it makes a new one.

Scenes made before design folders stay under `<data>/scenes/`, their renders under `<data>/renders/<sceneId>/`, and still open by id.

### Fonts

Inter is bundled. A `fontFamily` that isn't installed is fetched from [Google Fonts](https://fonts.google.com) once and cached in `<data>/fonts/` (tracked in `fonts/index.json`); the reply then starts with `fetched font <family> (<n> files)`. Fonts in `<data>/fonts/` and the `--fonts` folders are loaded too. Fonts are never taken from the machine's system fonts, so renders don't vary with what's installed.

### ffmpeg

Video clips, sounds, and MP4 and WebM output need [ffmpeg](https://ffmpeg.org) (`brew install ffmpeg`, `apt install ffmpeg`, `winget install ffmpeg`), run as a separate program. It's looked up on every call that needs it (`--ffmpeg`, else the PATH), so it can be installed without a restart; [`status`](#status) says which one is found. Without it, those calls are refused with how to install it, `scene_create` says `video off` and the same up front, and everything else works, APNG and GIF included.

## Security

- **Local files** are read only in the [workspace](#workspace) folders. A `path` starting with `~` is in the home folder, as in a shell; it is resolved through every symlink and `..` first, then must lie inside a workspace folder and be a regular file, so a link inside the folder can't lead outside it.
- **URLs** are fetched only over http(s); private and local addresses are refused, and every redirect is checked again.
- **Templates** follow the same rules for their images: a template from a URL reads images from the web only, never local files; one from a path reads only inside the workspace folders.
- **Base64** is taken only for still images.

## Limits

| What | Limit |
|---|---|
| An image, by any source | 50 MB |
| A video clip or sound, by `path` | 500 MB |
| A template file | 50 MB |
| `preview` | 384 px tall |

Limits of the scene itself (grid tracks, component depth, frame rates) are in [scene.md](scene.md#validation-and-limits).

## Errors

Errors come back as an MCP tool error (`isError: true`) with one line of text that names what failed and how to fix it. They leave the scene and its version unchanged; only a font fetched on the way stays cached. A batch error names the item that failed:

```text
/Users/me/secret.png is outside the folders the server may read (--folder)
no scene sael; designs: summer-sale
layers[0]: unknown field(s) fontsize for text layer; did you mean fontsize → fontSize
ops[0]: no layer with id nope
layers[0]: unknown token {{blue}}; tokens: brand, headline
row 2: no token headlin; tokens: accent, headline
layers[0]: token {{big}} doesn't suit fontSize: invalid type: string "huge", expected f32
give exactly one of url, path or base64
can't fetch https://example.com/photo.jpg: HTTP 404 Not Found; check the url, or add the file by path
template asset logo: can't fetch https://example.com/logo.svg: HTTP 403 Forbidden; check the url, or add the file by path
video layer intro: its clip stopped decoding at 2.0s (File ended prematurely); re-encode or replace the clip
the mp4 has 80 of its 125 frames: the encoder lost some; render again, or pass --encoder software
```
