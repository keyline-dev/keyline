//! Tests of which sounds a video carries, when, and the filters they make.

use serde_json::json;

use super::super::filters::{ducked, ffmpeg_args, tempo};
use super::{Mix, Source, merged, mix, spoken};
use crate::scene::{Scene, Volume};

#[test]
fn slow_motion_chains_tempo_steps() {
    assert_eq!(tempo(0.25), "atempo=0.5,atempo=0.5");
    assert_eq!(tempo(0.2), "atempo=0.5,atempo=0.5,atempo=0.8");
    assert_eq!(tempo(2.0), "atempo=2");
}

#[test]
fn each_shot_is_heard_in_its_time_and_muted_clips_not_at_all() {
    let clip = json!({"sha256": "c", "width": 10, "height": 10,
        "clip": {"duration": 5, "fps": 30, "audio": true}});
    let scene: Scene = serde_json::from_value(json!({"width": 10,
        "height": 10,
        "sizes": [{"id": "a", "width": 10, "height": 10}],
        "assets": {"v": clip},
        "layers": [
            {"type": "frame", "shot": {"duration": 1}, "children": [{"type": "video", "asset": "v", "muted": true}]},
            {"type": "frame", "hidden": true, "shot": {"duration": 2, "transition": {"type": "fade", "duration": 0.4}}, "children": [{"type": "video", "asset": "v", "delay": 0.1}]}]}))
    .unwrap();
    let s = mix(&scene, &scene.sizes[0], "/a".as_ref()).sources;
    assert_eq!(s.len(), 1, "{s:?}");
    assert!(
        (s[0].offset - 0.7).abs() < 1e-5 && (s[0].until - 2.6).abs() < 1e-5,
        "{s:?}"
    );
}

#[test]
fn a_size_hears_the_clips_it_draws() {
    let clip = |sha: &str| {
        json!({"sha256": sha, "width": 10, "height": 10,
            "clip": {"duration": 5, "fps": 30, "audio": true}})
    };
    let video =
        |asset: &str, w: u32| json!({"type": "video", "asset": asset, "width": w, "height": 10});
    let scene: Scene = serde_json::from_value(json!({"width": 100, "height": 100, "duration": 4,
        "sizes": [{"id": "a", "width": 100, "height": 100}, {"id": "b", "width": 100, "height": 100}],
        "assets": {"v": clip("v"), "wide": clip("wide"), "thin": clip("thin")},
        "layers": [
            {"type": "video", "asset": "v", "width": 10, "height": 10,
             "media": {"b": {"trimStart": 3}}},
            {"type": "video", "asset": "v", "width": 10, "height": 10,
             "media": {"b": {"muted": true}}},
            {"type": "firstFit", "width": 50, "height": 10, "media": {"b": {"width": 90}},
             "children": [video("wide", 80), video("thin", 40)]}]}))
    .unwrap();
    let heard = |i: usize| -> Vec<(String, f32)> {
        mix(&scene, &scene.sizes[i], "/a".as_ref())
            .sources
            .iter()
            .map(|s| {
                (
                    s.file.file_name().unwrap().to_string_lossy().into_owned(),
                    s.start,
                )
            })
            .collect()
    };
    let v = |start: f32| ("v".to_owned(), start);
    assert_eq!(heard(0), [v(0.0), v(0.0), ("thin".to_owned(), 0.0)]);
    assert_eq!(heard(1), [v(3.0), ("wide".to_owned(), 0.0)]);
}

#[test]
fn the_soundtrack_plays_first_cut_to_the_video_with_its_fades() {
    let sound = json!({"sha256": "m", "width": 0, "height": 0,
        "clip": {"duration": 60, "fps": 0, "audio": true}});
    let scene: Scene = serde_json::from_value(json!({"width": 10, "height": 10,
        "duration": 4, "sizes": [{"id": "a", "width": 10, "height": 10}],
        "assets": {"m": sound},
        "audio": {"asset": "m", "volume": 0.5, "trimStart": 3, "fadeIn": 1, "fadeOut": 2}}))
    .unwrap();
    scene.validate().unwrap();
    let s = mix(&scene, &scene.sizes[0], "/a".as_ref()).sources;
    assert_eq!(s.len(), 1, "{s:?}");
    let (input, filter) = ffmpeg_args(&s);
    let path = std::path::Path::new("/a").join("m").display().to_string();
    assert_eq!(input, ["-i", path.as_str()]);
    assert_eq!(
        filter,
        "[1:a]atrim=start=3,asetpts=PTS-STARTPTS,atrim=0:4,asetpts=PTS-STARTPTS,volume=0.5,\
         afade=t=in:d=1,afade=t=out:st=2:d=2,atempo=1,adelay=0:all=1,apad,asetpts=N/SR/TB[a1];\
         [a1]amix=inputs=1:duration=longest:normalize=0[a]"
    );
}

#[test]
fn a_soundtrack_must_be_a_sound() {
    let scene: Scene = serde_json::from_value(json!({"width": 10, "height": 10,
        "sizes": [{"id": "a", "width": 10, "height": 10}],
        "assets": {"p": {"sha256": "p", "width": 10, "height": 10}},
        "audio": {"asset": "p"}}))
    .unwrap();
    let e = scene.validate().unwrap_err();
    assert!(e.starts_with("audio: p isn't a sound"), "{e}");
}

#[test]
fn a_sound_is_not_a_picture() {
    let sound = json!({"sha256": "m", "width": 0, "height": 0,
        "clip": {"duration": 60, "fps": 0, "audio": true}});
    for kind in ["image", "video"] {
        let scene: Scene = serde_json::from_value(json!({"width": 10, "height": 10,
            "sizes": [{"id": "a", "width": 10, "height": 10}], "assets": {"m": sound},
            "layers": [{"id": "l", "type": kind, "asset": "m"}]}))
        .unwrap();
        let e = scene.validate().unwrap_err();
        assert_eq!(e, "l: m is a sound; play it as the scene's audio", "{kind}");
    }
}

#[test]
fn the_track_is_trimmed_sped_and_delayed_to_its_clip() {
    let s = heard(2.0, 1.5, 4.0, 2.0, false);
    let later = Source {
        offset: 3.0,
        looping: true,
        ..s.clone()
    };
    let (input, filter) = ffmpeg_args(&[s, later]);
    assert_eq!(input, ["-i", "/a/clip", "-i", "/a/clip"]);
    assert_eq!(
        filter,
        "[1:a]atrim=start=2,asetpts=PTS-STARTPTS,atrim=0:5,asetpts=PTS-STARTPTS,atempo=2,\
         adelay=1500:all=1,apad,asetpts=N/SR/TB[a1];\
         [2:a]atrim=start=2,asetpts=PTS-STARTPTS,aloop=loop=-1:size=2147483647,atrim=0:2,\
         asetpts=PTS-STARTPTS,atempo=2,adelay=3000:all=1,apad,asetpts=N/SR/TB[a2];\
         [a1][a2]amix=inputs=2:duration=longest:normalize=0[a]"
    );
}

/// A clip heard from `offset` to `until`.
fn heard(start: f32, offset: f32, until: f32, speed: f32, looping: bool) -> Source {
    Source {
        name: "clip".into(),
        file: "/a/clip".into(),
        start,
        offset,
        until,
        speed,
        looping,
        volume: Volume::default(),
        fade_in: 0.0,
        fade_out: 0.0,
        ends: until,
        duck: 1.0,
        quiet: Vec::new(),
    }
}

#[test]
fn speech_in_the_clips_time_lands_in_the_videos() {
    let at = |s: &Source, speech: &[[f32; 2]]| spoken(s, 10.0, Some(speech));
    // From 2 s in, at double speed, playing from 1 s.
    let s = heard(2.0, 1.0, 20.0, 2.0, false);
    assert_eq!(at(&s, &[[4.0, 6.0]]), [(2.0, 3.0)]);
    assert_eq!(at(&s, &[[0.0, 4.0]]), [(1.0, 2.0)], "cut by the trim");
    assert_eq!(at(&s, &[[8.0, 99.0]]), [(4.0, 5.0)], "cut by the end");
    assert_eq!(spoken(&s, 10.0, None), [(1.0, 5.0)], "all that's heard");
    assert_eq!(at(&s, &[]), [], "nobody talks");
    assert_eq!(at(&s, &[[0.0, 1.0]]), [], "trimmed off");
    let past = heard(12.0, 1.0, 20.0, 1.0, false);
    assert_eq!(spoken(&past, 10.0, None), [], "nothing left to hear");
    let past = heard(12.0, 1.0, 20.0, 1.0, true);
    assert_eq!(spoken(&past, 10.0, None), [], "nor to loop");
    let silent = Source {
        volume: Volume::Level(0.0),
        ..s.clone()
    };
    assert_eq!(spoken(&silent, 10.0, None), [], "turned all the way down");
    assert_eq!(
        at(&silent, &[[4.0, 6.0]]),
        [(2.0, 3.0)],
        "told all the same"
    );
    // A shot that ends first.
    let cut = heard(0.0, 0.0, 3.0, 1.0, false);
    assert_eq!(at(&cut, &[[2.0, 5.0], [6.0, 7.0]]), [(2.0, 3.0)]);
    // A loop says it again each time round.
    let round = heard(6.0, 0.0, 9.0, 1.0, true);
    assert_eq!(at(&round, &[[7.0, 8.0]]), [(1.0, 2.0), (5.0, 6.0)]);
    // One too short for the soundtrack to return in ends all the same.
    let tiny = heard(9.9999, 0.0, 9.0, 1.0, true);
    assert_eq!(at(&tiny, &[[9.0, 10.0]]), [(0.0, 9.0)]);
}

#[test]
fn close_speech_is_one_drop() {
    assert_eq!(
        merged(vec![(5.0, 6.0), (1.0, 2.0), (2.5, 3.0), (1.2, 1.4)]),
        [(1.0, 3.0), (5.0, 6.0)]
    );
}

/// Two 3 s shots, a clip in each, over music; `clip` and `audio` are
/// merged into the first clip and the soundtrack.
fn talking(clip: &serde_json::Value, audio: &serde_json::Value) -> Scene {
    let sound = |fps: u32| {
        json!({"sha256": "c", "width": 10, "height": 10,
            "clip": {"duration": 60, "fps": fps, "audio": true}})
    };
    let mut first = json!({"id": "dana", "type": "video", "asset": "v"});
    crate::ops::merge_patch(&mut first, clip);
    let mut music = json!({"asset": "m"});
    crate::ops::merge_patch(&mut music, audio);
    let shot = |id: &str, child: serde_json::Value| json!({"id": id, "type": "frame", "shot": {"duration": 3}, "children": [child]});
    let scene: Scene = serde_json::from_value(json!({"width": 10, "height": 10,
        "sizes": [{"id": "a", "width": 10, "height": 10}],
        "assets": {"v": sound(30), "m": sound(0)},
        "audio": music,
        "layers": [shot("s1", first), shot("s2", json!({"id": "b", "type": "video", "asset": "v"}))]}))
    .unwrap();
    scene
}

#[test]
fn the_music_drops_for_speech_or_when_told_to() {
    let says = |clip: serde_json::Value, audio: serde_json::Value| {
        let scene = talking(&clip, &audio);
        scene.validate().unwrap();
        mix(&scene, &scene.sizes[0], "/a".as_ref()).facts().unwrap()
    };
    assert_eq!(says(json!({}), json!({})), "with sound");
    assert_eq!(
        says(json!({"speech": [[0.5, 1.5]]}), json!({})),
        "with sound, music at 20% 0.5–1.5 3–6s"
    );
    assert_eq!(
        says(json!({}), json!({"duck": 0.35})),
        "with sound, music at 35% 0–6s"
    );
    assert_eq!(
        says(json!({"speech": [[0.5, 1.5]]}), json!({"duck": false})),
        "with sound"
    );
    assert_eq!(
        says(json!({"trimStart": 40, "speech": [[0, 4]]}), json!({})),
        "with sound, music at 20% 3–6s, none of dana's speech is played"
    );
    assert_eq!(
        says(json!({"muted": true}), json!({"duck": true})),
        "with sound, music at 20% 3–6s"
    );
    // Saying nobody talks in one clip says nothing of the other.
    assert_eq!(says(json!({"speech": []}), json!({})), "with sound");
    assert_eq!(
        says(json!({"speech": []}), json!({"duck": true})),
        "with sound, music at 20% 3–6s"
    );
    assert_eq!(
        says(json!({"volume": 0}), json!({"duck": true})),
        "with sound, music at 20% 3–6s"
    );
}

#[test]
fn only_the_first_drops_are_listed() {
    let music = Source {
        name: "music".into(),
        duck: 0.2,
        quiet: (0..10u8)
            .map(|i| (f32::from(i) * 2.0, f32::from(i) * 2.0 + 1.0))
            .collect(),
        ..heard(0.0, 0.0, 20.0, 1.0, false)
    };
    let mix = Mix {
        sources: vec![music],
        ..Mix::default()
    };
    assert_eq!(
        mix.facts().unwrap(),
        "with sound, music at 20% 0–1 2–3 4–5 6–7 8–9 10–11 12–13 14–15s and 2 more"
    );
}

#[test]
fn a_drop_ends_as_speech_starts_and_long_lists_are_split() {
    let filter = ducked(&[(0.0, 1.0), (4.0, 5.5)], 0.2);
    assert_eq!(
        filter,
        ",asetnsamples=n=256:p=0,volume='1-0.8*(clip(min((t-(-0.3))/0.3,(1.6-t)/0.6),0,1)\
         +clip(min((t-(3.7))/0.3,(6.1-t)/0.6),0,1))':eval=frame"
    );
    let many: Vec<(f32, f32)> = (0..120)
        .map(|i| (i as f32 * 3.0, i as f32 * 3.0 + 1.0))
        .collect();
    assert_eq!(ducked(&many, 0.2).matches(",volume=").count(), 3);
}

#[test]
fn bad_speech_and_duck_say_how_to_write_them() {
    let e = |clip: serde_json::Value, audio: serde_json::Value| {
        talking(&clip, &audio).validate().unwrap_err()
    };
    assert!(e(json!({"speech": [[3, 1]]}), json!({})).starts_with("dana: speech is [[start, end]"));
    assert!(e(json!({"volume": -1}), json!({})).contains("volume is 0 or more"));
    assert_eq!(
        e(json!({}), json!({"duck": 3})),
        "audio: duck is the level under speech, 0 to 1"
    );
    // A size's own values are checked as the layer's are.
    for bad in [
        json!({"volume": -1}),
        json!({"speech": [[3, 1]]}),
        json!({"trimStart": -1}),
        json!({"playbackRate": 0}),
    ] {
        let e = e(json!({"media": {"a": bad}}), json!({}));
        assert!(e.starts_with("dana: "), "{bad}: {e}");
    }
}

/// A 10 s video with a 30 s `song` and a 2 s `voice` and `hit`, its tracks
/// `audio`.
fn tracks(audio: &serde_json::Value) -> Mix {
    let sound = |sha: &str, secs: u32| {
        json!({"sha256": sha, "width": 0, "height": 0,
            "clip": {"duration": secs, "fps": 0, "audio": true}})
    };
    let scene: Scene = serde_json::from_value(json!({"width": 10, "height": 10,
        "duration": 10, "sizes": [{"id": "a", "width": 10, "height": 10}],
        "assets": {"song": sound("s", 30), "voice": sound("v", 2), "hit": sound("h", 2)},
        "audio": audio}))
    .unwrap();
    scene.validate().unwrap();
    mix(&scene, &scene.sizes[0], "/a".as_ref())
}

/// The filters of the `n`th sound, from after its trim to its tempo.
fn shape(m: &Mix, n: usize) -> String {
    let (_, filter) = ffmpeg_args(&m.sources);
    let one = filter.split(';').nth(n).unwrap();
    let from = one.rfind("asetpts=PTS-STARTPTS").unwrap() + "asetpts=PTS-STARTPTS".len();
    one[from..one.rfind(",atempo").unwrap()].to_owned()
}

#[test]
fn each_track_plays_from_its_delay_to_its_end() {
    let m = tracks(&json!(["song",
        {"asset": "voice", "delay": 3, "trimStart": 0.5, "trimEnd": 1.5, "fadeIn": 0.25, "fadeOut": 0.25},
        {"asset": "hit", "delay": 9, "fadeOut": 0.5}]));
    let (_, filter) = ffmpeg_args(&m.sources);
    let parts: Vec<&str> = filter.split(';').collect();
    assert!(parts[0].contains("atrim=0:10") && parts[0].contains("adelay=0:"));
    assert!(
        parts[1].contains("atrim=start=0.5,")
            && parts[1].contains("atrim=0:1,")
            && parts[1].contains("adelay=3000:"),
        "{filter}"
    );
    assert_eq!(
        shape(&m, 1),
        ",afade=t=in:d=0.25,afade=t=out:st=0.75:d=0.25"
    );
    // Cut by the video's end, it fades before that.
    assert_eq!(shape(&m, 2), ",afade=t=out:st=0.5:d=0.5");
    assert!(filter.ends_with("[a1][a2][a3]amix=inputs=3:duration=longest:normalize=0[a]"));
}

#[test]
fn a_track_fades_where_its_sound_ends() {
    // 2 s long in a 10 s video.
    let m = tracks(&json!(["song", {"asset": "hit", "delay": 1, "fadeOut": 0.5}]));
    assert_eq!(shape(&m, 1), ",afade=t=out:st=1.5:d=0.5");
    // A lone one from the video's start fades with the video.
    let m = tracks(&json!({"asset": "hit", "fadeOut": 0.5}));
    assert_eq!(shape(&m, 0), ",afade=t=out:st=9.5:d=0.5");
}

#[test]
fn volume_points_are_in_the_videos_time() {
    let m = tracks(
        &json!([{"asset": "song", "volume": [[1, 1], [3, 0.5], [4, 1]]},
        {"asset": "hit", "delay": 2, "volume": [[2, 0], [3, 1]]}]),
    );
    assert_eq!(
        shape(&m, 0),
        ",asetnsamples=n=256:p=0,volume='1+(-0.5)*clip((t-(1))/2,0,1)\
         +(0.5)*clip((t-(3))/1,0,1)':eval=frame"
    );
    assert_eq!(
        shape(&m, 1),
        ",asetnsamples=n=256:p=0,volume='0+(1)*clip((t-(0))/1,0,1)':eval=frame"
    );
}

#[test]
fn a_clips_fades_and_points_keep_the_scenes_seconds_at_any_speed() {
    // A 60 s clip at double speed, half a second into its 3 s shot.
    let scene = talking(
        &json!({"playbackRate": 2, "delay": 0.5, "fadeIn": 1, "fadeOut": 0.5,
            "volume": [[1, 1], [2, 0]]}),
        &json!({}),
    );
    scene.validate().unwrap();
    let m = mix(&scene, &scene.sizes[0], "/a".as_ref());
    assert_eq!(
        shape(&m, 1),
        ",asetnsamples=n=256:p=0,volume='1+(-1)*clip((t-(1))/2,0,1)':eval=frame,\
         afade=t=in:d=2,afade=t=out:st=4:d=1"
    );
    // In the second shot, points count from its start, 3 s in.
    let mut scene = scene;
    scene.layers.swap(0, 1);
    let m = mix(&scene, &scene.sizes[0], "/a".as_ref());
    assert_eq!(
        m.sources[2].volume,
        Volume::Points(vec![[4.0, 1.0], [5.0, 0.0]])
    );
    // One that ends before its shot fades where it ends.
    let scene = talking(&json!({"trimStart": 59, "fadeOut": 0.5}), &json!({}));
    let m = mix(&scene, &scene.sizes[0], "/a".as_ref());
    assert_eq!(shape(&m, 1), ",afade=t=out:st=0.5:d=0.5");
}

#[test]
fn the_other_tracks_drop_under_a_voice() {
    let says = |audio: serde_json::Value| tracks(&audio).facts().unwrap();
    let voice = json!({"asset": "voice", "delay": 4, "speech": true});
    assert_eq!(
        says(json!(["song", voice, {"asset": "hit", "delay": 5}])),
        "with sound, song at 20% 4–6s, hit at 20% 4–6s"
    );
    // Told not to, or not playing then, a track keeps its level.
    assert_eq!(
        says(json!([{"asset": "song", "duck": 0.5}, voice,
            {"asset": "hit", "delay": 5, "duck": false}, {"asset": "hit", "delay": 0.5}])),
        "with sound, song at 50% 4–6s"
    );
    // `speech` is in the file's own seconds; without it, nobody talks.
    assert_eq!(
        says(json!(["song", {"asset": "voice", "delay": 4, "trimStart": 1, "speech": [[1, 1.5]]}])),
        "with sound, song at 20% 4–4.5s"
    );
    assert_eq!(says(json!(["song", "voice"])), "with sound");
    assert_eq!(
        says(json!([{"asset": "song", "duck": true}, "voice"])),
        "with sound"
    );
}

#[test]
fn a_track_nobody_hears_is_named() {
    let says = |audio: serde_json::Value| tracks(&audio).facts().unwrap();
    assert_eq!(
        says(json!(["song", {"asset": "hit", "delay": 10}])),
        "with sound, hit isn't heard"
    );
    assert_eq!(
        says(json!([{"asset": "hit", "delay": 1, "trimStart": 2}])),
        "no sound, hit isn't heard"
    );
    assert_eq!(
        says(json!(["song", {"asset": "voice", "delay": 4, "speech": [[4, 6]]}])),
        "with sound, none of voice's speech is played"
    );
}
