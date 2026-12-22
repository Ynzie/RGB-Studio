//! The Rust effects must draw what src/effects.js draws.
//! Regenerate the recorded frames with `node tools/gen-effect-fixtures.js`.

use rgb_core::effects::{list, Effects, Params, Rgb};
use rgb_core::rgbw;
use serde_json::{json, Value};

fn fixtures() -> Value {
    serde_json::from_str(include_str!("fixtures/effects.json")).unwrap()
}

/// Same generator as the one in the fixture script.
fn mulberry32(mut a: u32) -> impl FnMut() -> f64 + Send {
    move || {
        a = a.wrapping_add(0x6D2B_79F5);
        let mut t = (a ^ (a >> 15)).wrapping_mul(a | 1);
        t ^= t.wrapping_add((t ^ (t >> 7)).wrapping_mul(t | 61));
        f64::from(t ^ (t >> 14)) / 4_294_967_296.0
    }
}

fn unhex(s: &str) -> Vec<Rgb> {
    (0..s.len() / 6)
        .map(|i| Rgb::from_hex(&s[i * 6..i * 6 + 6]))
        .collect()
}

fn assert_close(got: &[Rgb], want: &str, what: &str) {
    let want = unhex(want);
    assert_eq!(got.len(), want.len(), "length: {what}");
    for (i, (g, w)) in got.iter().zip(&want).enumerate() {
        let near = |a: u8, b: u8| a.abs_diff(b) <= 1;
        assert!(
            near(g.r, w.r) && near(g.g, w.g) && near(g.b, w.b),
            "LED {i}: {g:?} != {w:?}, {what}"
        );
    }
}

#[test]
fn every_effect_matches_the_javascript() {
    let f = fixtures();
    let seed = f["seed"].as_u64().unwrap() as u32;
    let cases = f["cases"].as_array().unwrap();
    assert!(!cases.is_empty());
    for case in cases {
        let id = case[0].as_str().unwrap();
        let count = case[1].as_u64().unwrap() as usize;
        let ring = case[2] == 1;
        let mut params = f["params"][case[3].as_u64().unwrap() as usize].clone();
        params["colors"] = f["colorLists"][case[4].as_u64().unwrap() as usize].clone();
        let p = Params::from_json(&params);
        let what = format!("{id} count={count} ring={ring} {params}");

        let mut fx = Effects::with_rng(Box::new(mulberry32(seed)));
        let frames = case[5].as_array().unwrap();
        if f["stateful"].as_array().unwrap().contains(&case[0]) {
            let mut last = Vec::new();
            for i in 0..f["frames"].as_u64().unwrap() {
                last = fx.render(id, i as f64 / 30.0, count, &p, "k", ring);
            }
            assert_close(&last, frames[0].as_str().unwrap(), &what);
        } else {
            for (t, want) in f["times"].as_array().unwrap().iter().zip(frames) {
                let t = t.as_f64().unwrap();
                let got = fx.render(id, t, count, &p, "k", ring);
                assert_close(&got, want.as_str().unwrap(), &format!("{what} t={t}"));
            }
        }
    }
}

#[test]
fn list_matches() {
    let got = serde_json::to_string(&list()).unwrap();
    assert_eq!(got, fixtures()["list"].to_string());
}

#[test]
fn rgbw_matches() {
    let f = fixtures();
    let phys = unhex(f["rgbw"]["input"].as_str().unwrap());
    let slots = rgbw::slots(phys.len());
    assert_eq!(slots as u64, f["rgbw"]["slots"].as_u64().unwrap());
    for mode in f["rgbw"]["modes"].as_array().unwrap() {
        let name = mode[0].as_str().unwrap();
        let got: String = rgbw::pack(&phys, slots, name)
            .iter()
            .map(|c| c.hex())
            .collect();
        assert_eq!(got, mode[1].as_str().unwrap(), "{name}");
    }
}

#[test]
fn odd_color_strings_read_like_the_javascript() {
    let mut fx = Effects::new();
    for case in fixtures()["hex"].as_array().unwrap() {
        let p = Params::from_json(&json!({ "colors": [case[0]] }));
        let got = fx.render("static", 0.0, 1, &p, "k", false);
        assert_eq!(got[0].hex(), case[1].as_str().unwrap(), "{}", case[0]);
    }
}

#[test]
fn unknown_effect_renders_static() {
    let mut fx = Effects::new();
    let p = Params::from_json(&json!({ "colors": ["#102030"] }));
    let got = fx.render("nope", 3.0, 3, &p, "k", false);
    assert_eq!(
        got,
        vec![
            Rgb {
                r: 16,
                g: 32,
                b: 48
            };
            3
        ]
    );
}

#[test]
fn params_fall_back_to_defaults() {
    for v in [
        json!(null),
        json!({}),
        json!({ "speed": null, "brightness": "9", "scale": [], "colors": [] }),
        json!({ "colors": "#00ff00" }),
    ] {
        let p = Params::from_json(&v);
        assert_eq!((p.speed, p.brightness, p.scale), (50.0, 100.0, 50.0), "{v}");
        assert_eq!(p.colors, ["#ff0000"], "{v}");
    }
}

#[test]
fn non_string_colors_read_like_the_javascript() {
    let mut fx = Effects::new();
    let mut first = |v: Value| {
        let p = Params::from_json(&json!({ "colors": [v] }));
        fx.render("static", 0.0, 1, &p, "k", false)[0].hex()
    };
    // Empty values take the effect's own color; anything else is parsed as text.
    assert_eq!(first(json!(null)), "ff0000");
    assert_eq!(first(json!(0)), "ff0000");
    assert_eq!(first(json!(123)), "000123");
    assert_eq!(first(json!({})), "000000");
}

#[test]
fn hostile_values_never_panic() {
    let odd = [
        f64::NAN,
        f64::INFINITY,
        f64::NEG_INFINITY,
        -1e300,
        -7.3,
        0.0,
        1e300,
    ];
    let mut fx = Effects::with_rng(Box::new(|| f64::NAN));
    let mut wild = Effects::with_rng(Box::new(|| 7.5));
    for info in list() {
        for &v in &odd {
            for &t in &odd {
                for colors in [
                    vec![],
                    vec![String::new()],
                    vec!["#fff".into(), "junk".into()],
                ] {
                    let p = Params {
                        speed: v,
                        brightness: v,
                        scale: v,
                        colors,
                    };
                    for count in [0, 1, 2, 7, 40] {
                        assert_eq!(fx.render(info.id, t, count, &p, "k", true).len(), count);
                        assert_eq!(wild.render(info.id, t, count, &p, "k", false).len(), count);
                    }
                }
            }
        }
        let p = Params::from_json(&json!({}));
        assert!(fx.render(info.id, 1.0, usize::MAX, &p, "k", false).len() <= usize::from(u16::MAX));
    }
    assert_eq!(rgbw::slots(usize::MAX), usize::MAX.div_ceil(3));
    assert!(rgbw::pack(&[], usize::MAX, "rgbw").len() < 100_000);
}

#[test]
fn memory_is_separate_for_each_effect_and_key() {
    let p = Params::from_json(&json!({ "speed": 100 }));
    let run = |others: bool| {
        let mut fx = Effects::with_rng(Box::new(|| 0.5));
        let mut last = Vec::new();
        for i in 0..30 {
            let t = f64::from(i) / 30.0;
            last = fx.render("candle", t, 4, &p, "a", false);
            if others {
                fx.render("sparkle", t + 9.0, 4, &p, "a", false);
                fx.render("candle", t + 9.0, 4, &p, "b", false);
            }
        }
        last
    };
    assert_eq!(run(true), run(false));
}
