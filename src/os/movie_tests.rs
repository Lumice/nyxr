//! The same small files on every system, with whatever decoder it has.
use super::{Movie, Sample};
use crate::film::Source;
use crate::voice::Picture;

fn all(m: &mut Movie) -> (usize, usize, Picture) {
    let (mut pic, mut sound) = (Picture::default(), vec![]);
    let (mut frames, mut samples) = (0, 0);
    loop {
        match m.next(&mut pic, &mut sound).unwrap() {
            Sample::Video(..) => frames += 1,
            Sample::Sound(_) => samples += sound.len(),
            Sample::End => return (frames, samples, pic),
        }
    }
}

#[test]
fn a_movie_plays_and_seeks_here() {
    let file = include_bytes!("../../tests/film.mp4");
    let open = || Movie::open(Source::test(file));
    // Linux loads the decoder at run time, and it may not be installed.
    let mut m = match open() {
        Err(()) if cfg!(target_os = "linux") => return,
        m => m.unwrap(),
    };
    assert!((2900..=3100).contains(&m.duration), "{}", m.duration);
    let (frames, samples, pic) = all(&mut m);
    assert!((44..=46).contains(&frames), "{frames} pictures");
    assert!((270_000..300_000).contains(&samples), "{samples} samples");
    assert_eq!((pic.w, pic.h), (160, 90));
    assert!(pic.planes[0].iter().any(|v| *v > 100));
    m.seek(2100).unwrap();
    let (frames, ..) = all(&mut m);
    assert!((10..=20).contains(&frames), "{frames} pictures after seeking");
    assert!(Movie::open(Source::test(&file[..128])).is_err());
}

/// 1080 isn't a multiple of 16, so decoders keep eight lines more.
#[test]
fn full_hd_plays_here() {
    let mut m = match Movie::open(Source::test(include_bytes!("../../tests/hd.mp4"))) {
        Err(()) if cfg!(target_os = "linux") => return,
        m => m.unwrap(),
    };
    let (frames, _, pic) = all(&mut m);
    assert_eq!((frames, pic.w, pic.h), (3, 1920, 1080));
    // Plain red: the colours would be off if the extra lines counted as colour.
    let mid = |p: &[u8]| (p[0], p[p.len() / 2], p[p.len() - 1]);
    for (plane, want) in pic.planes.iter().zip([63u8, 102, 240]) {
        let (a, b, c) = mid(plane);
        assert!([a, b, c].iter().all(|v| v.abs_diff(want) < 22), "{a} {b} {c}, not {want}");
    }
}
