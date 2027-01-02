use std::time::Duration;

use serde_json::json;

use super::codes::*;
use super::tally::{CALL, Tally};
use super::*;

/// The events of a call of `tool` that does `work`.
fn events(tool: Tool, ok: bool, work: impl FnOnce()) -> Vec<Event> {
    let tally = Arc::<Tally>::default();
    CALL.sync_scope(Arc::clone(&tally), work);
    tally.events(tool, Duration::from_millis(500), ok)
}

/// The corrections `work` makes, each with its count.
fn corrections(work: impl FnOnce()) -> Vec<(&'static str, u32)> {
    let corrected = |e| match e {
        Event::InputCorrected(c) => Some((c.correction.code().as_str(), c.count)),
        _ => None,
    };
    let all = events(Tool::LayerAdd, true, work);
    all.into_iter().filter_map(corrected).collect()
}

#[test]
fn events_have_no_room_for_text() {
    // `Copy` rules out `String`, and the fields name no `str`.
    const fn plain<T: Copy + 'static>() {}
    const { plain::<Event>() };
    let source = include_str!("event.rs");
    let fields = source.split("impl From<Duration>").next().unwrap();
    for line in fields.lines().filter(|l| !l.trim_start().starts_with("//")) {
        assert!(!line.contains("str") || line.contains("struct"), "{line}");
    }
}

#[test]
fn privacy_md_lists_every_word_there_is() {
    let page = include_str!("../../PRIVACY.md");
    let mut words: Vec<&str> = Event::NAMES.to_vec();
    macro_rules! all {
        ($($list:ident)+) => { $(words.extend($list::ALL.iter().map(|c| c.code().as_str()));)+ };
    }
    all!(Tool Format Renderer Warning Hint LayerType Correction ErrorCode);
    for tool in [Tool::SceneCreate, Tool::Render] {
        for e in events(tool, true, || {
            asked(crate::render::Format::Png, &[], 0);
            corrected(Correction::Warp);
        }) {
            words.extend(e.attributes().iter().map(|(name, _)| *name));
        }
    }
    words.push("error");
    for word in words {
        // `warnings.<type>` is listed by its type.
        let word = match word.split_once('.') {
            Some(("warnings" | "hints" | "layers", kind)) => kind,
            _ => word,
        };
        assert!(
            page.contains(&format!("`{word}`")),
            "PRIVACY.md lacks {word}"
        );
    }
}

#[test]
fn codes_are_in_order_and_different() {
    for (i, c) in Correction::ALL.iter().enumerate() {
        assert_eq!(*c as usize, i);
    }
    let mut codes: Vec<Code> = ErrorCode::ALL.iter().map(|c| c.code()).collect();
    codes.sort_unstable();
    codes.dedup();
    assert_eq!(codes.len(), ErrorCode::ALL.len());
    assert_eq!(Tool::named("render"), Tool::Render);
    assert_eq!(Tool::named("rm -rf"), Tool::Unknown);
}

#[test]
fn without_a_call_nothing_is_counted() {
    assert!(!recording());
    corrected(Correction::Flex);
    failed(ErrorCode::Other);
    let _timer = stage(Stage::Draw);
    assert!(!carry(recording)());
}

#[test]
fn a_correction_counts_once_however_often_the_input_is_read() {
    let layer = json!({"type": "stack", "id": "a", "children": [
        {"type": "rectangle", "width": 20, "borderRadius": "4px"},
        {"type": "rectangle", "cornerRadius": 4, "width": 20},
    ]});
    let read = corrections(|| {
        let layer = crate::ops::parse_layer(&layer).unwrap();
        // As kept, it's in the scene's own form.
        let kept = serde_json::to_value(&layer).unwrap();
        crate::ops::parse_layer(&kept).unwrap();
        again(|| crate::ops::parse_layer(&json!({"type": "rectangle"})).unwrap());
    });
    assert_eq!(
        read,
        [
            ("type_stack", 1),
            ("type_rectangle", 2),
            ("corner_radius", 1),
            ("px_string", 1)
        ]
    );
}

#[test]
fn a_stage_leaves_out_the_stages_inside_it() {
    let all = events(Tool::Render, true, || {
        asked(crate::render::Format::Png, &[], 2);
        let _draw = stage(Stage::Draw);
        std::thread::sleep(Duration::from_millis(20));
        {
            let _decode = stage(Stage::Decode);
            std::thread::sleep(Duration::from_millis(60));
        }
        // Another thread's work is still this call's.
        std::thread::scope(|s| {
            s.spawn(carry(cache_miss));
        });
        took(Stage::Encode, Duration::from_secs(1));
        drawn_on(true);
    });
    let [Event::RenderFinished(r)] = all[..] else {
        panic!("{all:?}")
    };
    assert!(r.decode >= Duration::from_millis(60), "{r:?}");
    assert!(r.draw < Duration::from_millis(60), "{r:?}");
    assert_eq!(r.encode, Duration::from_secs(1));
    assert_eq!((r.rows, r.cache_misses, r.renderer), (2, 1, Renderer::Gpu));
}

#[test]
fn a_failure_keeps_its_first_code_and_reports_no_edit() {
    let inner: Result<(), ()> = Err(());
    let all = events(Tool::LayerAdd, false, || {
        let _ = inner.code(ErrorCode::UnknownIcon).code(ErrorCode::Other);
    });
    let tool = Tool::LayerAdd;
    let error = ErrorCode::UnknownIcon;
    assert_eq!(all, [Event::CallFailed(CallFailed { tool, error })]);
    // Refused before the tool saw it.
    let error = ErrorCode::BadArguments;
    let none = events(tool, false, || {});
    assert_eq!(none, [Event::CallFailed(CallFailed { tool, error })]);
}

#[test]
fn an_error_gotten_over_isnt_why_a_call_fails() {
    let all = events(Tool::Render, false, || {
        tried(|| failed(ErrorCode::NoFfmpeg));
        failed(ErrorCode::UnknownSize);
        tried(|| failed(ErrorCode::NoFfmpeg));
    });
    let (tool, error) = (Tool::Render, ErrorCode::UnknownSize);
    assert_eq!(all, [Event::CallFailed(CallFailed { tool, error })]);
}

#[test]
fn an_edit_leaves_out_what_didnt_occur() {
    let all = events(Tool::LayerAdd, true, || {
        operations(3);
        warned(Warning::Overflow);
        warned(Warning::Overflow);
        hinted(Hint::TextFill, 0);
    });
    assert_eq!(
        all[0].attributes(),
        [
            ("tool", Tool::LayerAdd.code().into()),
            ("operations", Value::Int(3)),
            ("duration_ms", Value::Ms(500.0)),
            ("warnings.overflow", Value::Int(2)),
        ]
    );
}
