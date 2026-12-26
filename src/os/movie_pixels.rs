//! NV12, as returned by both native source readers.
use crate::voice::Picture;

pub fn valid(w: usize, h: usize) -> bool {
    (1..=1920).contains(&w) && (1..=1920).contains(&h) && w * h <= 1920 * 1080
}

pub fn nv12(p: &mut Picture, size: (usize, usize), y: (&[u8], usize), uv: (&[u8], usize), turn: u32) -> Option<()> {
    let (w, h) = size;
    if !valid(w, h) {
        return None;
    }
    (p.w, p.h) = if turn % 2 == 1 { (h, w) } else { (w, h) };
    p.full = false;
    for (i, out) in p.planes.iter_mut().enumerate() {
        let (w, h, (data, pitch), step) = if i == 0 { (w, h, y, 1) } else { (w.div_ceil(2), h.div_ceil(2), uv, 2) };
        if pitch < step * w || pitch > 16384 || data.len() < (h - 1) * pitch + w * step {
            return None;
        }
        out.resize(w * h, 0);
        for row in 0..h {
            let src = &data[row * pitch..];
            if i == 0 && turn == 0 {
                out[row * w..][..w].copy_from_slice(&src[..w]);
                continue;
            }
            for x in 0..w {
                let at = match turn {
                    1 => x * h + h - 1 - row,
                    2 => w * h - 1 - row * w - x,
                    3 => (w - 1 - x) * h + row,
                    _ => row * w + x,
                };
                out[at] = src[x * step + usize::from(i == 2)];
            }
        }
    }
    Some(())
}

#[test]
fn padded_rotation() {
    let mut p = Picture::default();
    let y = (&[1, 2, 3, 0, 4, 5, 6, 0][..], 4);
    nv12(&mut p, (3, 2), y, (&[9, 8, 7, 6], 4), 1).unwrap();
    assert_eq!((p.w, p.h), (2, 3));
    assert_eq!(p.planes, [vec![4, 1, 5, 2, 6, 3], vec![9, 7], vec![8, 6]]);
    assert!(nv12(&mut p, (3, 2), y, (&[0; 3], 4), 0).is_none());
}
