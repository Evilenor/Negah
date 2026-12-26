//! Runs the editor's real Enhance and Remove object code on one raw BGRA picture, so the
//! before/after pictures in the README are the program's own output. Built by
//! tools/make_showcase.py with plain `rustc`; no other dependencies.
#![allow(dead_code)]

#[path = "../src/fill.rs"]
mod fill;
#[path = "../src/heal.rs"]
mod heal;
#[path = "../src/paint.rs"]
mod paint;
mod decode {
    pub struct Frame {
        pub px: Vec<u8>,
        pub delay: u32,
    }
    pub struct Image {
        pub w: u32,
        pub h: u32,
        pub frames: Vec<Frame>,
    }
}

/// showcase enhance|remove <in> <out> <width> <height> [radius x y x y ...]
fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let n = |i: usize| a[i].parse::<f32>().expect("number");
    let (w, h) = (n(3) as u32, n(4) as u32);
    let px = std::fs::read(&a[1]).expect("input");
    let img = decode::Image { w, h, frames: vec![decode::Frame { px, delay: 0 }] };
    let out = if a[0] == "enhance" {
        heal::enhance(&img)
    } else {
        let points: Vec<(f32, f32)> = (6..a.len()).step_by(2).map(|i| (n(i), n(i + 1))).collect();
        let mask = paint::stroke(w, h, &points, n(5)).expect("stroke");
        fill::erase(&img, &mask)
    };
    std::fs::write(&a[2], &out.frames[0].px).expect("output");
}
