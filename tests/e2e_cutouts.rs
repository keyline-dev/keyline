//! End-to-end: masks and cutouts made by another tool reach a scene through
//! `asset_add` as plain image files. A mask picks out one object of a photo
//! and stays on it at every size, however the photo is placed, and a
//! cutout's shadow follows its shape.

// Test support: a panic is how a test reports failure.
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod common;

use common::Mcp;
use common::golden::rgba;
use serde_json::{Value, json};

/// The masked mug's color, in the photo and in its cutout. The photo's
/// other object is 24 away from it in blue.
const MUG: [u8; 3] = [230, 110, 40];

/// How far apart two channels may be and still be the same color: a soft
/// edge, enlarged or read from a mipmap, fades out over a few px.
const NEAR: u8 = 8;
/// How far from the mug's outline its soft edge is left out, in px.
const SOFT: usize = 5;

/// A render's pixels.
struct Shot {
    size: String,
    w: usize,
    h: usize,
    px: Vec<[u8; 4]>,
}

impl Shot {
    fn is(&self, i: usize, color: [u8; 3]) -> bool {
        self.px[i]
            .iter()
            .zip(color)
            .all(|(a, b)| a.abs_diff(b) <= NEAR)
    }

    /// Which pixels are `color`.
    fn of(&self, color: [u8; 3]) -> Vec<bool> {
        (0..self.px.len()).map(|i| self.is(i, color)).collect()
    }

    /// How many of the pixels within `r` of pixel `i` are in `set`, and how
    /// many there are.
    fn around(&self, set: &[bool], i: usize, r: usize) -> (usize, usize) {
        let (x, y) = (i % self.w, i / self.w);
        let xs = x.saturating_sub(r)..(x + r + 1).min(self.w);
        let ys = y.saturating_sub(r)..(y + r + 1).min(self.h);
        let all = xs.len() * ys.len();
        let within = ys.flat_map(|y| xs.clone().map(move |x| (x, y)));
        (within.filter(|(x, y)| set[y * self.w + x]).count(), all)
    }
}

/// A scene at a square, a wide and a tall size, with the fixture `files`.
async fn scene(mcp: &Mcp, files: &[&str]) -> String {
    let sizes = json!([{"id": "square", "width": 320, "height": 320},
        {"id": "wide", "width": 600, "height": 200}, {"id": "tall", "width": 200, "height": 500}]);
    let create = json!({"sizes": sizes, "background": "#22306E"});
    let id = mcp.ok("scene_create", create).await;
    let id = id.split(' ').next().unwrap().to_owned();
    for file in files {
        let from = format!(
            "{}/tests/fixtures/cutouts/{file}.png",
            env!("CARGO_MANIFEST_DIR")
        );
        let path = mcp.workspace().join(format!("{file}.png"));
        std::fs::copy(from, &path).unwrap();
        mcp.ok(
            "asset_add",
            json!({"sceneId": id, "id": file, "path": path.to_str().unwrap()}),
        )
        .await;
    }
    id
}

async fn add(mcp: &Mcp, id: &str, layers: Value) {
    let reply = mcp
        .ok("layer_add", json!({"sceneId": id, "layers": layers}))
        .await;
    assert!(reply.lines().next().unwrap().ends_with(" ok"), "{reply}");
}

async fn shots(mcp: &Mcp, id: &str) -> Vec<Shot> {
    let rendered = mcp.ok("render", json!({"sceneId": id})).await;
    let shots: Vec<Shot> = common::files(&rendered)
        .map(|(size, path)| {
            let ((w, h), px) = rgba(&std::fs::read(path).unwrap());
            Shot {
                size: size.to_owned(),
                w: usize::try_from(w).unwrap(),
                h: usize::try_from(h).unwrap(),
                px: px.as_chunks::<4>().0.to_vec(),
            }
        })
        .collect();
    assert_eq!(shots.len(), 3, "{rendered}");
    shots
}

#[tokio::test]
async fn a_mask_recolors_one_object_at_every_size() {
    let mcp = Mcp::start("cutouts-mask").await;
    for placed in [
        json!({}),
        json!({"focus": [0.2, 0.9]}),
        json!({"subject": [0.25, 0.43, 0.27, 0.39]}),
        json!({"crop": {"x": 0.15, "y": 0.3, "width": 0.75, "height": 0.6}}),
        json!({"fit": "contain", "focus": [0, 1]}),
        json!({"fit": "fill"}),
    ] {
        let id = scene(&mcp, &["photo", "mug-mask"]).await;
        let image = |own: Value| {
            let mut l = json!({"type": "image", "width": "fill", "height": "fill"});
            for from in [&placed, &own] {
                l.as_object_mut()
                    .unwrap()
                    .extend(from.as_object().unwrap().clone());
            }
            l
        };
        add(&mcp, &id, json!([image(json!({"asset": "photo"}))])).await;
        let before = shots(&mcp, &id).await;
        add(
            &mcp,
            &id,
            json!([
                image(json!({"id": "mug-mask", "asset": "mug-mask"})),
                image(json!({"asset": "photo", "filter": {"hueRotate": 180},
                    "mask": {"layer": "mug-mask", "mode": "luminance"}})),
            ]),
        )
        .await;
        for (old, new) in before.iter().zip(&shots(&mcp, &id).await) {
            let at = format!("{placed} {}", old.size);
            let mug = old.of(MUG);
            let (mut inside, mut outside) = (0, 0);
            for i in 0..mug.len() {
                let [r, g, b, _] = old.px[i];
                let same = new.is(i, [r, g, b]);
                // The pixels at the mug's own soft edge may go either way.
                match old.around(&mug, i, SOFT) {
                    (n, all) if n == all => {
                        assert!(
                            new.px[i][2] > new.px[i][0],
                            "{at}: mug pixel {i} kept its color"
                        );
                        inside += 1;
                    }
                    (0, _) => {
                        assert!(
                            same,
                            "{at}: pixel {i} isn't the mug but changed: {:?} {:?}",
                            old.px[i], new.px[i]
                        );
                        outside += 1;
                    }
                    _ => {}
                }
            }
            assert!(
                inside > 1000 && outside > 10_000,
                "{at}: {inside} {outside}"
            );
        }
    }
    mcp.stop().await;
}

#[tokio::test]
async fn a_cutouts_shadow_follows_its_shape_on_a_new_background() {
    let mcp = Mcp::start("cutouts-shadow").await;
    let id = scene(&mcp, &["mug-cutout"]).await;
    let backdrop = [0x22, 0x30, 0x6E];
    add(
        &mcp,
        &id,
        json!([{"id": "mug", "type": "image", "asset": "mug-cutout", "fit": "contain",
            "x": "10%", "y": "10%", "width": "80%", "height": "80%"}]),
    )
    .await;
    let plain = shots(&mcp, &id).await;
    let (dx, dy) = (18, 24);
    let shadow = json!({"x": dx, "y": dy, "blur": 0, "color": "#000000"});
    mcp.ok(
        "layer_update",
        json!({"sceneId": id, "ops": [{"target": {"id": "mug"}, "set": {"shadow": shadow}}]}),
    )
    .await;
    for (old, new) in plain.iter().zip(&shots(&mcp, &id).await) {
        let mug = old.of(MUG);
        let (mut shaded, mut clear) = (0, 0);
        for i in 0..mug.len() {
            // No halo: an edge pixel is a mix of the mug and the new background.
            let mixed = (0..3).all(|c| {
                let (a, b) = (MUG[c].min(backdrop[c]), MUG[c].max(backdrop[c]));
                (a.saturating_sub(2)..=b.saturating_add(2)).contains(&old.px[i][c])
            });
            assert!(mixed, "{}: pixel {i} is {:?}", old.size, old.px[i]);
            let (x, y) = (i % old.w, i / old.w);
            if old.around(&mug, i, SOFT).0 > 0 {
                continue;
            }
            // Where the mug is, one shadow offset back from here.
            let caster = match (x.checked_sub(dx), y.checked_sub(dy)) {
                (Some(x), Some(y)) => old.around(&mug, y * old.w + x, SOFT),
                _ => (0, 1),
            };
            match caster {
                (n, all) if n == all => {
                    assert!(new.is(i, [0, 0, 0]), "{}: no shadow at {x},{y}", old.size);
                    shaded += 1;
                }
                (0, _) => {
                    assert!(
                        new.is(i, backdrop),
                        "{}: shadow at {x},{y}: {:?}",
                        old.size,
                        new.px[i]
                    );
                    clear += 1;
                }
                _ => {}
            }
        }
        assert!(
            shaded > 300 && clear > 10_000,
            "{}: {shaded} {clear}",
            old.size
        );
        // Through the handle's hole the new background shows.
        let row = (0..old.h).max_by_key(|y| {
            let row = &mug[y * old.w..(y + 1) * old.w];
            row.windows(2).filter(|w| w[0] != w[1]).count()
        });
        let row = row.unwrap() * old.w;
        let turns = mug[row..row + old.w].windows(2).filter(|w| w[0] != w[1]);
        assert!(turns.count() >= 4, "{}: the handle has a hole", old.size);
    }
    mcp.stop().await;
}
