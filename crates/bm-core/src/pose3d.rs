//! 3D 骨架檔（二進位，BMP3 v1）。
//!
//! 每個人、每幀、每個關節存 [x, y, z, 重投影誤差]（f32，公尺／像素）；看不到的點是 NaN。
//! 時間軸是參考機位的時間。

use crate::math::V3;
use crate::obs::{Obs, Unseen};
use crate::skeleton::{Joint, JOINT_COUNT};
use crate::time::TimeUs;
use std::fs::File;
use std::io::{self, BufReader, BufWriter, Read, Write};
use std::path::Path;

pub const MAGIC: [u8; 4] = *b"BMP3";
pub const VERSION: u32 = 1;
/// 檔頭位元組數：magic 4＋version 4＋fps 8＋n 8＋關節數 4＋人數 4
const HEADER_BYTES: u64 = 32;

#[derive(Debug, Clone, PartialEq)]
pub struct Track3 {
    pub id: u32,
    /// n_frames × JOINT_COUNT × 4
    pub data: Vec<f32>,
}

impl Track3 {
    pub fn new(id: u32, n_frames: usize) -> Self {
        Track3 { id, data: vec![f32::NAN; n_frames * JOINT_COUNT * 4] }
    }

    pub fn set(&mut self, f: usize, j: Joint, p: V3, err: f64) {
        let o = (f * JOINT_COUNT + j.index()) * 4;
        self.data[o] = p[0] as f32;
        self.data[o + 1] = p[1] as f32;
        self.data[o + 2] = p[2] as f32;
        self.data[o + 3] = err as f32;
    }

    pub fn joint(&self, f: usize, j: Joint) -> Obs<V3> {
        let o = (f * JOINT_COUNT + j.index()) * 4;
        match self.data.get(o..o + 3) {
            Some(v) if v.iter().all(|x| x.is_finite()) => Obs::Seen([v[0] as f64, v[1] as f64, v[2] as f64]),
            Some(_) => Obs::Unseen(Unseen::Inconsistent),
            None => Obs::Unseen(Unseen::NoData),
        }
    }

    pub fn err(&self, f: usize, j: Joint) -> Option<f64> {
        let o = (f * JOINT_COUNT + j.index()) * 4 + 3;
        self.data.get(o).filter(|x| x.is_finite()).map(|x| *x as f64)
    }

    pub fn mid(&self, f: usize, a: Joint, b: Joint) -> Obs<V3> {
        self.joint(f, a).zip(self.joint(f, b)).map(|(p, q)| [(p[0] + q[0]) / 2.0, (p[1] + q[1]) / 2.0, (p[2] + q[2]) / 2.0])
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Pose3Store {
    pub fps: f64,
    pub times_us: Vec<TimeUs>,
    pub tracks: Vec<Track3>,
}

impl Pose3Store {
    pub fn new(fps: f64, times_us: Vec<TimeUs>) -> Self {
        Pose3Store { fps, times_us, tracks: Vec::new() }
    }

    pub fn n_frames(&self) -> usize {
        self.times_us.len()
    }

    pub fn track(&self, id: u32) -> Option<&Track3> {
        self.tracks.iter().find(|t| t.id == id)
    }

    pub fn frame_at(&self, t: TimeUs) -> usize {
        match self.times_us.binary_search(&t) {
            Ok(i) => i,
            Err(0) => 0,
            Err(i) if i >= self.times_us.len() => self.times_us.len().saturating_sub(1),
            Err(i) => {
                if t - self.times_us[i - 1] <= self.times_us[i] - t {
                    i - 1
                } else {
                    i
                }
            }
        }
    }

    pub fn frames_between(&self, t0: TimeUs, t1: TimeUs) -> std::ops::Range<usize> {
        let a = self.times_us.partition_point(|&t| t < t0);
        let b = self.times_us.partition_point(|&t| t <= t1);
        a..b.max(a)
    }

    pub fn write_to(&self, path: &Path) -> io::Result<()> {
        let mut w = BufWriter::new(File::create(path)?);
        w.write_all(&MAGIC)?;
        w.write_all(&VERSION.to_le_bytes())?;
        w.write_all(&self.fps.to_le_bytes())?;
        w.write_all(&(self.times_us.len() as u64).to_le_bytes())?;
        w.write_all(&(JOINT_COUNT as u32).to_le_bytes())?;
        w.write_all(&(self.tracks.len() as u32).to_le_bytes())?;
        for t in &self.times_us {
            w.write_all(&t.to_le_bytes())?;
        }
        for tr in &self.tracks {
            w.write_all(&tr.id.to_le_bytes())?;
            for v in &tr.data {
                w.write_all(&v.to_le_bytes())?;
            }
        }
        w.flush()
    }

    pub fn read_from(path: &Path) -> io::Result<Pose3Store> {
        let mut r = BufReader::new(File::open(path)?);
        let mut b4 = [0u8; 4];
        let mut b8 = [0u8; 8];
        r.read_exact(&mut b4)?;
        if b4 != MAGIC {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "不是 3D 骨架檔（BMP3）"));
        }
        r.read_exact(&mut b4)?;
        if u32::from_le_bytes(b4) != VERSION {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "3D 骨架檔版本不支援"));
        }
        r.read_exact(&mut b8)?;
        let fps = f64::from_le_bytes(b8);
        r.read_exact(&mut b8)?;
        let n = u64::from_le_bytes(b8) as usize;
        r.read_exact(&mut b4)?;
        let nj = u32::from_le_bytes(b4) as usize;
        if nj != JOINT_COUNT {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "關節數不符"));
        }
        r.read_exact(&mut b4)?;
        let nt = u32::from_le_bytes(b4) as usize;
        // 先比對檔案大小：檔頭被改大或檔案被截斷時，直接配置會讓外掛被系統殺掉（抓不到錯誤）
        let need = (n as u128) * 8 + (nt as u128) * (4 + (n as u128) * (JOINT_COUNT as u128) * 16);
        let have = std::fs::metadata(path)?.len().saturating_sub(HEADER_BYTES) as u128;
        if need != have {
            return Err(io::Error::new(io::ErrorKind::InvalidData, format!("3D 骨架檔不完整或檔頭不合理（宣稱 {n} 幀 × {nt} 人，需要 {need} 位元組，實際 {have}）")));
        }
        let mut times = Vec::with_capacity(n);
        for _ in 0..n {
            r.read_exact(&mut b8)?;
            times.push(i64::from_le_bytes(b8));
        }
        let mut tracks = Vec::with_capacity(nt);
        for _ in 0..nt {
            r.read_exact(&mut b4)?;
            let id = u32::from_le_bytes(b4);
            let mut data = vec![0f32; n * JOINT_COUNT * 4];
            for v in data.iter_mut() {
                r.read_exact(&mut b4)?;
                *v = f32::from_le_bytes(b4);
            }
            tracks.push(Track3 { id, data });
        }
        Ok(Pose3Store { fps, times_us: times, tracks })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 檔頭的幀數被改大：以前直接配置記憶體，外掛被系統殺掉；現在回清楚的錯誤。
    #[test]
    fn inflated_header_is_an_error() {
        let d = std::env::temp_dir().join(format!("bm-p3-{}-{}", std::process::id(), crate::time::unix_now()));
        std::fs::create_dir_all(&d).unwrap();
        let p = d.join("a.bmp3");
        let st = Pose3Store { fps: 30.0, times_us: vec![0, 33_333], tracks: vec![Track3 { id: 1, data: vec![0.0; 2 * JOINT_COUNT * 4] }] };
        st.write_to(&p).unwrap();
        assert_eq!(Pose3Store::read_from(&p).unwrap().times_us.len(), 2);
        let mut b = std::fs::read(&p).unwrap();
        b[16..24].copy_from_slice(&(1u64 << 40).to_le_bytes());
        std::fs::write(&p, &b).unwrap();
        let e = Pose3Store::read_from(&p).unwrap_err().to_string();
        assert!(e.contains("檔頭不合理"), "{e}");
    }

    #[test]
    fn roundtrip() {
        let mut s = Pose3Store::new(120.0, vec![0, 8333, 16667]);
        let mut t = Track3::new(1, 3);
        t.set(1, Joint::LeftKnee, [0.1, -2.0, 0.5], 1.5);
        s.tracks.push(t);
        let p = std::env::temp_dir().join(format!("bmp3-{}.bin", std::process::id()));
        s.write_to(&p).unwrap();
        let r = Pose3Store::read_from(&p).unwrap();
        assert_eq!(r.times_us, s.times_us);
        let k = r.tracks[0].joint(1, Joint::LeftKnee).seen().copied().unwrap();
        assert!((k[1] + 2.0).abs() < 1e-6);
        assert!(!r.tracks[0].joint(0, Joint::LeftKnee).is_seen());
        assert_eq!(r.frame_at(9000), 1);
    }
}
