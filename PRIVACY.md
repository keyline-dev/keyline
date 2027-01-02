# Privacy

keyline runs on your machine, with no account. It sends no usage data unless you turn telemetry on, and telemetry never includes your designs.

## What stays on your machine

Each design's scene and renders are files in a folder of its own in the workspace: `~/keyline`, the folders given with `--folder`, or, with the Claude Code plugin, the project folder. The images you add, their decoded pixels and the font cache are in keyline's data folder (`~/.keyline-mcp`, or the folder given with `--data`). They stay there until you delete them. keyline reads other local files only inside the workspace folders, and writes only in a design's folder, the data folder and, if you ask for one, a [telemetry](#telemetry-off-unless-you-turn-it-on) file.

## What keyline fetches

keyline connects to the network only for these:

- **Google Fonts** (`fonts.googleapis.com`, `fonts.gstatic.com`): when a design uses a font that isn't installed, keyline downloads it once and caches it. The request names the font family; Google sees your IP address. [Google's privacy policy](https://policies.google.com/privacy) applies.
- **URLs the agent gives it**: an image, video, sound, color look or template added by URL is downloaded from that address, and a copy is kept in the data folder. When the URL is used again, keyline asks that address whether the file changed, and downloads it again only if it did or if the server can't say. Only a hash of the URL is kept with the copy, not the URL. Private and local addresses are refused.
- **GitHub** (`github.com`): the Claude Code plugin, when `keyline-mcp` isn't installed, downloads the release matching its version once from GitHub Releases and checks it against the release's `SHA256SUMS`. [GitHub's privacy statement](https://docs.github.com/site-policy/privacy-policies/github-general-privacy-statement) applies.

- **A telemetry server**: only if you turn telemetry on, as described below.

Your designs, text and images are never sent anywhere: renders are drawn locally, and no model generates pixels. If you turn telemetry on, it sends counts and timings about them, listed below.

## Telemetry, off unless you turn it on

Without the `--telemetry` setting, keyline records nothing, sends nothing and creates no install id.

| Setting | What happens |
|---|---|
| none, or `--telemetry off` | Nothing is recorded or sent |
| `--telemetry show` | Each record is printed to standard error; nothing is sent |
| `--telemetry file:<path>` | Records are added to that file on your machine. At 10 MB it is renamed to `<path>.1`, replacing the previous one |
| `--telemetry <https URL>` | Records are sent to that server, which you or your company chose. Its owner's privacy policy applies |
| `--telemetry on` | Records are sent to keyline's own server. This version has no address for it, so keyline stops with an error |

To turn it off, remove the setting and restart keyline. `DO_NOT_TRACK=1` also turns off `--telemetry on`. Whenever keyline is sending, it says so at startup, with the address and how to stop.

**What is in it:** only numbers and codes from fixed lists. Never text, prompts, file names, paths, URLs, font names, token names or values, the ids of designs, layers or images, or error messages.

There are four kinds of record. Times are in milliseconds and leave out downloads.

**`keyline.render.finished`**, one for each successful render:

| Field | Value |
|---|---|
| `format` | `png` `jpeg` `webp` `pdf` `apng` `gif` `mp4` `webm` |
| `width`, `height` | The largest size drawn, in pixels |
| `sizes`, `rows` | How many of each; `rows` is 0 without rows |
| `frames` | Frames drawn, all files together; 0 for stills |
| `total_ms` | The whole render |
| `layout_ms`, `decode_ms`, `draw_ms`, `encode_ms` | Each stage, added up over all files. Files are drawn at the same time, so together these can be more than `total_ms` |
| `renderer` | `gpu` `cpu` `mixed`; `cpu` too when nothing had to be drawn again |
| `cache_hits`, `cache_misses` | How many photos were already in memory, and how many weren't |

**`keyline.edit.finished`**, one for each successful edit:

| Field | Value |
|---|---|
| `tool` | `scene_create` `asset_add` `layer_add` `layer_update` |
| `operations` | Layers or changes in the edit |
| `duration_ms` | The whole edit |
| `warnings.<type>` | Problems found in the whole design, one per layer and size: `truncated` `breaks` `overflow` `clipped` `hidden` `overlaps` `covered` `leader` `unsafe` `missing_asset` `contrast` `shadow_clipped` `invisible` |
| `hints.<type>` | Hints given to the AI: `dollar_token` `tag_field` `text_fill` |
| `layers.<type>` | Layers added: `text` `image` `video` `icon` `rect` `ellipse` `line` `polygon` `path` `frame` `spacer` `first_fit` `use` |

Types that didn't occur are left out.

**`keyline.input.corrected`**, one for each kind of mistake keyline corrected in what the AI wrote:

| Field | Value |
|---|---|
| `tool` | The tool, as above, or `scene_describe` `render` `status` |
| `correction` | `type_stack` `type_rectangle` `type_shape` `type_shot` `icon_name` `line_ends` `frame_direction` `combine_paint` `plural_name` `corner_radius` `color_as_fill` `background` `stroke_width` `line_color` `layout_word` `warp` `overflow` `display` `visible` `priority_word` `flex_shrink` `flex` `spacer_min` `font_weight_word` `align_start_end` `order_as_index` `track_xy` `track_name` `padding_string` `padding_sides` `margin_sides` `place_words` `px_string` `shadow_string` `border` `gradient_stops` `gradient_fields` `gradient_type` `filter_name` `filter_exposure` `filter_white_balance` `filter_slider` `filter_levels` `filter_curve_bytes` `filter_color_names` `sound_start` `sound_speech` `sound_volume` `dollar_token` |
| `count` | How many times |

**`keyline.call.failed`**, one for each call that failed:

| Field | Value |
|---|---|
| `tool` | The tool, as above, or `unknown` |
| `error` | `bad_arguments` `unknown_field` `bad_value` `bad_operation` `name_taken` `bad_template` `unknown_scene` `unknown_layer` `unknown_size` `unknown_asset` `unknown_token` `unknown_style` `unknown_component` `unknown_icon` `bad_asset` `asset_too_large` `file_not_found` `path_refused` `url_refused` `download_failed` `font_unavailable` `disk_failed` `over_limit` `unsupported_format` `no_ffmpeg` `ffmpeg_failed` `render_failed` `timed_out` `cancelled` `other` |

**Sent with each batch:** keyline's version (`service.version`), your operating system (`os.type`), your processor type (`host.arch`) and the install id (`keyline.install_id`). The server also sees your IP address, as with any request. If you set `--telemetry-header-file`, the header in that file goes to your server too.

**The install id** is a random number, made the first time keyline sends telemetry and kept in `telemetry-id` in the data folder. It isn't made from anything about you or your machine, but it links one installation's records together. Delete the file to get a new one. It is never written to a local telemetry file.

**An example, complete:**

```json
{"resourceLogs":[{
  "resource":{"attributes":[
    {"key":"service.name","value":{"stringValue":"keyline-mcp"}},
    {"key":"service.version","value":{"stringValue":"0.13.1"}},
    {"key":"os.type","value":{"stringValue":"darwin"}},
    {"key":"host.arch","value":{"stringValue":"arm64"}},
    {"key":"keyline.install_id","value":{"stringValue":"3f0c9a52-7d1e-4b86-9a44-c25e8b1f6d70"}}]},
  "scopeLogs":[{"scope":{"name":"keyline"},"logRecords":[{
    "timeUnixNano":"1798761600000000000",
    "observedTimeUnixNano":"1798761600000000000",
    "severityNumber":9,
    "eventName":"keyline.render.finished",
    "attributes":[
      {"key":"format","value":{"stringValue":"png"}},
      {"key":"width","value":{"intValue":"1080"}},
      {"key":"height","value":{"intValue":"1920"}},
      {"key":"sizes","value":{"intValue":"3"}},
      {"key":"rows","value":{"intValue":"0"}},
      {"key":"frames","value":{"intValue":"0"}},
      {"key":"total_ms","value":{"doubleValue":212.4}},
      {"key":"layout_ms","value":{"doubleValue":9.1}},
      {"key":"decode_ms","value":{"doubleValue":96.3}},
      {"key":"draw_ms","value":{"doubleValue":41.7}},
      {"key":"encode_ms","value":{"doubleValue":238.5}},
      {"key":"renderer","value":{"stringValue":"gpu"}},
      {"key":"cache_hits","value":{"intValue":"2"}},
      {"key":"cache_misses","value":{"intValue":"1"}}]}]}]}]}
```

## The website

keyline.dev is a static site on Cloudflare Pages, with no cookies. It counts visits with Cloudflare Web Analytics, which sets no cookies and doesn't fingerprint visitors. Pages load fonts from Google Fonts, and the home page reads the latest release from GitHub's API.

## Contact

Questions about privacy: open an issue at https://github.com/keyline-dev/keyline/issues, or see [SECURITY.md](SECURITY.md) to report something privately.
