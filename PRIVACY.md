# Privacy

keyline runs on your machine and collects nothing: no accounts, no telemetry, no analytics, and no data sent to us.

## What stays on your machine

Each design's scene and renders are files in a folder of its own in the workspace: `~/keyline`, the folders given with `--folder`, or, with the Claude Code plugin, the project folder. The images you add, their decoded pixels and the font cache are in keyline's data folder (`~/.keyline-mcp`, or the folder given with `--data`). They stay there until you delete them. keyline reads other local files only inside the workspace folders, and writes only in a design's folder and the data folder.

## What keyline fetches

keyline connects to the network only for these:

- **Google Fonts** (`fonts.googleapis.com`, `fonts.gstatic.com`): when a design uses a font that isn't installed, keyline downloads it once and caches it. The request names the font family; Google sees your IP address. [Google's privacy policy](https://policies.google.com/privacy) applies.
- **URLs the agent gives it**: an image, video, sound, color look or template added by URL is downloaded from that address, and a copy is kept in the data folder. When the URL is used again, keyline asks that address whether the file changed, and downloads it again only if it did or if the server can't say. Only a hash of the URL is kept with the copy, not the URL. Private and local addresses are refused.
- **GitHub** (`github.com`): the Claude Code plugin, when `keyline-mcp` isn't installed, downloads the release matching its version once from GitHub Releases and checks it against the release's `SHA256SUMS`. [GitHub's privacy statement](https://docs.github.com/site-policy/privacy-policies/github-general-privacy-statement) applies.

Nothing about your designs is sent anywhere: renders are drawn locally, and no model generates pixels.

## The website

keyline.dev is a static site on Cloudflare Pages, with no cookies. It counts visits with Cloudflare Web Analytics, which sets no cookies and doesn't fingerprint visitors. Pages load fonts from Google Fonts, and the home page reads the latest release from GitHub's API.

## Contact

Questions about privacy: open an issue at https://github.com/keyline-dev/keyline/issues, or see [SECURITY.md](SECURITY.md) to report something privately.
