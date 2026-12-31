//! Copy one camera plane to I420 in display order. Chroma may be interleaved.
pub fn plane(to: &mut [u8], from: &[u8], size: (usize, usize), pitch: usize, step: usize, turn: i32) -> bool {
    let (w, h) = size;
    if w == 0
        || h == 0
        || to.len() != w * h
        || !matches!(step, 1 | 2)
        || pitch < (w - 1) * step + 1
        || from.len() < (h - 1) * pitch + (w - 1) * step + 1
    {
        return false;
    }
    for (y, row) in from.chunks(pitch).take(h).enumerate() {
        let line = &row[..(w - 1) * step + 1];
        match turn {
            0 if step == 1 => to[y * w..(y + 1) * w].copy_from_slice(line),
            0 => {
                for x in 0..w {
                    to[y * w + x] = line[x * step];
                }
            }
            90 => {
                for x in 0..w {
                    to[x * h + h - 1 - y] = line[x * step];
                }
            }
            180 => {
                for x in 0..w {
                    to[(h - y) * w - 1 - x] = line[x * step];
                }
            }
            270 => {
                for x in 0..w {
                    to[(w - 1 - x) * h + y] = line[x * step];
                }
            }
            _ => return false,
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn padded_camera_planes_turn_without_mirroring() {
        let mut to = [0; 6];
        let from = [1, 0, 2, 0, 3, 0, 0, 0, 4, 0, 5, 0, 6];
        for (turn, expect) in
            [(0, [1, 2, 3, 4, 5, 6]), (90, [4, 1, 5, 2, 6, 3]), (180, [6, 5, 4, 3, 2, 1]), (270, [3, 6, 2, 5, 1, 4])]
        {
            assert!(plane(&mut to, &from, (3, 2), 8, 2, turn));
            assert_eq!(to, expect);
            assert!(plane(&mut to, &[1, 2, 3, 0, 4, 5, 6], (3, 2), 4, 1, turn));
            assert_eq!(to, expect);
        }
        assert!(!plane(&mut to, &from[..12], (3, 2), 8, 2, 90));
    }
}
