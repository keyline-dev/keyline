//! The GPU lost, short of room, and left idle.

use std::sync::atomic::{AtomicUsize, Ordering};

use skia_safe::{Color, Paint, Rect};

use super::*;

/// A device of the test's own; `None` on a machine without a GPU.
fn device(open: fn() -> Option<Gpu>, idle: Duration) -> Option<&'static Device> {
    let device = Box::leak(Box::new(Device::new(open, idle)));
    device.available().then_some(device)
}

fn red_square(canvas: &Canvas) {
    let mut red = Paint::default();
    red.set_color(Color::RED);
    canvas.clear(Color::WHITE);
    canvas.draw_rect(Rect::from_wh(10.0, 10.0), &red);
}

fn assert_red_square(image: &Image) {
    let px = image.peek_pixels().unwrap();
    assert_eq!(px.get_color((5, 5)), Color::RED);
    assert_eq!(px.get_color((15, 15)), Color::WHITE);
}

/// Loses the GPU that `canvas` draws on, as a driver reset does.
fn lose(canvas: &Canvas) {
    canvas.direct_context().unwrap().abandon();
}

#[test]
fn a_lost_gpu_is_opened_again_and_the_render_repeated() {
    static OPENED: AtomicUsize = AtomicUsize::new(0);
    let counted = || {
        OPENED.fetch_add(1, Ordering::Relaxed);
        open()
    };
    let Some(device) = device(counted, Duration::from_secs(9)) else {
        return;
    };
    let mut tries = 0;
    let image = device.render(20, 20, |canvas| {
        tries += 1;
        red_square(canvas);
        if tries == 1 {
            lose(canvas);
        }
        Ok(())
    });
    assert_red_square(&image.unwrap().unwrap());
    assert_eq!((tries, OPENED.load(Ordering::Relaxed)), (2, 2));
    // Lost both times: the CPU's turn, and the next render starts afresh.
    let mut tries = 0;
    let image = device.render(20, 20, |canvas| {
        tries += 1;
        lose(canvas);
        Ok(())
    });
    assert!(image.unwrap().is_none());
    assert_eq!(tries, 2);
    let image = device.render(20, 20, |canvas| {
        red_square(canvas);
        Ok(())
    });
    assert_red_square(&image.unwrap().unwrap());
}

#[test]
fn a_canvas_too_big_for_the_gpu_is_left_to_the_cpu() {
    let Some(device) = device(open, Duration::from_secs(9)) else {
        return;
    };
    let image = device.render(200_000, 10, |_| panic!("no canvas to draw on"));
    assert!(image.unwrap().is_none());
}

#[test]
fn unused_memory_is_freed_and_the_gpu_still_works() {
    let Some(device) = device(open, Duration::from_millis(50)) else {
        return;
    };
    let held = || {
        let turn = device.turn();
        turn.gpu
            .as_ref()
            .unwrap()
            .context
            .resource_cache_usage()
            .resource_bytes
    };
    let render = || {
        let image = device.render(2000, 2000, |canvas| {
            red_square(canvas);
            Ok(())
        });
        assert_red_square(&image.unwrap().unwrap());
    };
    for _ in 0..2 {
        render();
        let start = Instant::now();
        while held() > 0 {
            assert!(start.elapsed() < Duration::from_secs(20), "{} held", held());
            thread::sleep(Duration::from_millis(10));
        }
    }
}
