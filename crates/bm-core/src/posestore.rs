//! 骨架資料的二進位檔（`.bmps`）。
//!
//! 一小時 60 fps、四個人的骨架，用 JSON 存會上 GB；這裡用定長的小端序二進位，外掛讀取很快。
//! 沒有資料的點存 NaN，讀出時變成 `Obs::Unseen`。
//!
//! 每個人只存「第一次出現到最後一次出現」那一段（記憶體跟著實際有資料的長度走，
//! 不是總幀數 × 人數：追蹤斷成很多短片段時也不會爆量）。
//!
//! 格式 v2：
//! ```text
//! magic "BMPS" | version u32 | width u32 | height u32 | fps f64 | n_joints u32 | n_frames u64 | n_tracks u32
//! times_us i64 × n_frames
//! 每個人：id u32 | start u64 | span u64 | kpts f32 × (span × n_joints × 3)  (x, y, 信心) | bbox_h f32 × span
//! ```
//! v1（每個人都存滿 n_frames，沒有 start、span）照樣讀得進來。

use crate::math::V2;
use crate::obs::{Obs, Unseen};
use crate::skeleton::{Joint, Pose2, ALL_JOINTS, JOINT_COUNT, LOWER_BODY};
use crate::time::TimeUs;
use std::fs::File;
use std::io::{self, BufReader, BufWriter, Read, Write};
use std::path::Path;

pub const MAGIC: [u8; 4] = *b"BMPS";
pub const VERSION: u32 = 2;
/// 檔頭位元組數：magic 4＋version 4＋width 4＋height 4＋fps 8＋n_joints 4＋n_frames 8＋n_tracks 4
const HEADER_BYTES: u64 = 40;
const STRIDE: usize = JOINT_COUNT * 3;

#[derive(Debug, Clone, PartialEq)]
pub struct TrackData {
    pub id: u32,
    /// 整段影片的幀數（邏輯長度）
    n_frames: usize,
    /// 有存的那一段從第幾幀開始；`bbox_h.len()` 是這一段的長度
    start: usize,
    kpts: Vec<f32>,
    bbox_h: Vec<f32>,
}

impl TrackData {
    pub fn new(id: u32, n_frames: usize) -> Self {
        TrackData { id, n_frames, start: 0, kpts: Vec::new(), bbox_h: Vec::new() }
    }

    /// 這個人有資料的那一段（第一次到最後一次出現）
    pub fn span(&self) -> std::ops::Range<usize> {
        self.start..self.start + self.bbox_h.len()
    }

    /// 讓存的那一段涵蓋 `frame`，回傳它在段內的位置
    fn slot(&mut self, frame: usize) -> usize {
        assert!(frame < self.n_frames, "第 {frame} 幀超出 {} 幀", self.n_frames);
        if self.bbox_h.is_empty() {
            self.start = frame;
        } else if frame < self.start {
            let pre = self.start - frame;
            self.kpts.splice(0..0, std::iter::repeat_n(f32::NAN, pre * STRIDE));
            self.bbox_h.splice(0..0, std::iter::repeat_n(f32::NAN, pre));
            self.start = frame;
        }
        let i = frame - self.start;
        if i >= self.bbox_h.len() {
            self.kpts.resize((i + 1) * STRIDE, f32::NAN);
            self.bbox_h.resize(i + 1, f32::NAN);
        }
        i
    }

    fn at(&self, frame: usize) -> Option<usize> {
        self.span().contains(&frame).then(|| frame - self.start)
    }

    pub fn set(&mut self, frame: usize, j: Joint, x: f64, y: f64, conf: f64) {
        let o = self.slot(frame) * STRIDE + j.index() * 3;
        self.kpts[o] = x as f32;
        self.kpts[o + 1] = y as f32;
        self.kpts[o + 2] = conf as f32;
    }

    pub fn set_bbox_h(&mut self, frame: usize, h: f64) {
        let i = self.slot(frame);
        self.bbox_h[i] = h as f32;
    }

    /// 原始值（x, y, 信心）；沒有資料時回傳 `None`。
    pub fn raw(&self, frame: usize, j: Joint) -> Option<[f32; 3]> {
        let o = self.at(frame)? * STRIDE + j.index() * 3;
        let v = [self.kpts[o], self.kpts[o + 1], self.kpts[o + 2]];
        if v[0].is_nan() || v[1].is_nan() {
            None
        } else {
            Some(v)
        }
    }

    pub fn joint(&self, frame: usize, j: Joint, conf_thr: f64) -> Obs<V2> {
        match self.raw(frame, j) {
            None => Obs::Unseen(Unseen::NoData),
            Some(v) if (v[2] as f64) < conf_thr => Obs::Unseen(Unseen::LowConfidence),
            Some(v) => Obs::Seen([v[0] as f64, v[1] as f64]),
        }
    }

    pub fn pose(&self, frame: usize, conf_thr: f64) -> Pose2 {
        let mut p = crate::skeleton::unseen_pose(Unseen::NoData);
        for j in ALL_JOINTS {
            p[j.index()] = self.joint(frame, j, conf_thr);
        }
        p
    }

    pub fn bbox_h(&self, frame: usize) -> Obs<f64> {
        let Some(i) = self.at(frame) else { return Obs::Unseen(Unseen::NoData) };
        let v = self.bbox_h[i];
        if v.is_nan() || v <= 0.0 {
            Obs::Unseen(Unseen::NoData)
        } else {
            Obs::Seen(v as f64)
        }
    }

    pub fn n_frames(&self) -> usize {
        self.n_frames
    }

    /// 實際占用的記憶體（位元組，只算骨架與框高）
    pub fn stored_bytes(&self) -> usize {
        (self.kpts.len() + self.bbox_h.len()) * 4
    }

    /// 至少有一幀出現下半身的點（步法分析的前提）。
    pub fn has_lower_body(&self) -> bool {
        self.span().any(|f| LOWER_BODY.iter().any(|j| self.raw(f, *j).is_some()))
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct PoseStore {
    pub width: u32,
    pub height: u32,
    pub fps: f64,
    pub times_us: Vec<TimeUs>,
    pub tracks: Vec<TrackData>,
}

impl PoseStore {
    pub fn new(width: u32, height: u32, fps: f64, times_us: Vec<TimeUs>) -> Self {
        PoseStore { width, height, fps, times_us, tracks: Vec::new() }
    }

    pub fn n_frames(&self) -> usize {
        self.times_us.len()
    }

    pub fn track(&self, id: u32) -> Option<&TrackData> {
        self.tracks.iter().find(|t| t.id == id)
    }

    pub fn track_mut_or_insert(&mut self, id: u32) -> &mut TrackData {
        if let Some(i) = self.tracks.iter().position(|t| t.id == id) {
            &mut self.tracks[i]
        } else {
            let n = self.n_frames();
            self.tracks.push(TrackData::new(id, n));
            self.tracks.last_mut().expect("剛加入")
        }
    }

    /// 最接近時間 t 的幀。
    pub fn frame_at(&self, t: TimeUs) -> usize {
        match self.times_us.binary_search(&t) {
            Ok(i) => i,
            Err(0) => 0,
            Err(i) if i >= self.times_us.len() => self.times_us.len().saturating_sub(1),
            Err(i) => {
                if (t - self.times_us[i - 1]) <= (self.times_us[i] - t) {
                    i - 1
                } else {
                    i
                }
            }
        }
    }

    /// 時間落在 [t0, t1] 的幀。
    pub fn frames_between(&self, t0: TimeUs, t1: TimeUs) -> std::ops::Range<usize> {
        let a = self.times_us.partition_point(|&t| t < t0);
        let b = self.times_us.partition_point(|&t| t <= t1);
        a..b.max(a)
    }

    pub fn write_to(&self, path: &Path) -> io::Result<()> {
        let mut w = BufWriter::new(File::create(path)?);
        w.write_all(&MAGIC)?;
        w.write_all(&VERSION.to_le_bytes())?;
        w.write_all(&self.width.to_le_bytes())?;
        w.write_all(&self.height.to_le_bytes())?;
        w.write_all(&self.fps.to_le_bytes())?;
        w.write_all(&(JOINT_COUNT as u32).to_le_bytes())?;
        w.write_all(&(self.n_frames() as u64).to_le_bytes())?;
        w.write_all(&(self.tracks.len() as u32).to_le_bytes())?;
        for t in &self.times_us {
            w.write_all(&t.to_le_bytes())?;
        }
        for tr in &self.tracks {
            w.write_all(&tr.id.to_le_bytes())?;
            w.write_all(&(tr.start as u64).to_le_bytes())?;
            w.write_all(&(tr.bbox_h.len() as u64).to_le_bytes())?;
            for v in &tr.kpts {
                w.write_all(&v.to_le_bytes())?;
            }
            for v in &tr.bbox_h {
                w.write_all(&v.to_le_bytes())?;
            }
        }
        w.flush()
    }

    pub fn read_from(path: &Path) -> io::Result<PoseStore> {
        let mut r = BufReader::new(File::open(path)?);
        let mut magic = [0u8; 4];
        r.read_exact(&mut magic)?;
        if magic != MAGIC {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "不是骨架檔（BMPS）"));
        }
        let version = read_u32(&mut r)?;
        if version != 1 && version != VERSION {
            return Err(io::Error::new(io::ErrorKind::InvalidData, format!("骨架檔版本 {version} 不支援")));
        }
        let width = read_u32(&mut r)?;
        let height = read_u32(&mut r)?;
        let fps = f64::from_le_bytes(read_bytes::<8>(&mut r)?);
        let n_joints = read_u32(&mut r)? as usize;
        if n_joints != JOINT_COUNT {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "關節數不符"));
        }
        let n_frames = u64::from_le_bytes(read_bytes::<8>(&mut r)?) as usize;
        let n_tracks = read_u32(&mut r)? as usize;
        // 先比對檔案大小：檔頭被改大或檔案被截斷時，直接配置會讓外掛被系統殺掉（抓不到錯誤）
        let have = std::fs::metadata(path)?.len().saturating_sub(HEADER_BYTES) as u128;
        let bad = |need: u128| {
            io::Error::new(io::ErrorKind::InvalidData, format!("骨架檔不完整或檔頭不合理（宣稱 {n_frames} 幀 × {n_tracks} 人，至少要 {need} 位元組，實際 {have}）"))
        };
        let per_frame = (STRIDE as u128 + 1) * 4;
        let mut need = (n_frames as u128) * 8 + (n_tracks as u128) * if version == 1 { 4 + (n_frames as u128) * per_frame } else { 20 };
        if need > have || (version == 1 && need != have) {
            return Err(bad(need));
        }
        let mut times_us = Vec::with_capacity(n_frames);
        let mut buf8 = vec![0u8; n_frames * 8];
        r.read_exact(&mut buf8)?;
        for c in buf8.chunks_exact(8) {
            times_us.push(i64::from_le_bytes(c.try_into().expect("8 bytes")));
        }
        let mut tracks = Vec::with_capacity(n_tracks);
        for _ in 0..n_tracks {
            let id = read_u32(&mut r)?;
            let (start, span) = if version == 1 {
                (0, n_frames)
            } else {
                let s = u64::from_le_bytes(read_bytes::<8>(&mut r)?) as usize;
                let n = u64::from_le_bytes(read_bytes::<8>(&mut r)?) as usize;
                need += (n as u128) * per_frame;
                if s.checked_add(n).is_none_or(|e| e > n_frames) || need > have {
                    return Err(bad(need));
                }
                (s, n)
            };
            let kpts = read_f32s(&mut r, span * STRIDE)?;
            let bbox_h = read_f32s(&mut r, span)?;
            tracks.push(TrackData { id, n_frames, start, kpts, bbox_h });
        }
        if version != 1 && need != have {
            return Err(bad(need));
        }
        Ok(PoseStore { width, height, fps, times_us, tracks })
    }
}

fn read_bytes<const N: usize>(r: &mut impl Read) -> io::Result<[u8; N]> {
    let mut b = [0u8; N];
    r.read_exact(&mut b)?;
    Ok(b)
}

fn read_u32(r: &mut impl Read) -> io::Result<u32> {
    Ok(u32::from_le_bytes(read_bytes::<4>(r)?))
}

fn read_f32s(r: &mut impl Read, n: usize) -> io::Result<Vec<f32>> {
    let mut buf = vec![0u8; n * 4];
    r.read_exact(&mut buf)?;
    Ok(buf.chunks_exact(4).map(|c| f32::from_le_bytes(c.try_into().expect("4 bytes"))).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn many_short_fragments_cost_only_their_own_length() {
        // 一小時 30 fps、追蹤斷成 40 段、每段 1 秒：以前每段都配滿整小時（約 1 GB），現在只配實際那一段
        let n = 108_000;
        let mut s = PoseStore::new(1920, 1080, 30.0, (0..n as i64).map(|i| i * 33_333).collect());
        for k in 0..40u32 {
            let f0 = k as usize * 2_500 + 100;
            for f in f0..f0 + 30 {
                s.track_mut_or_insert(k).set(f, Joint::LeftAnkle, 1.0, 2.0, 0.9);
            }
        }
        let bytes: usize = s.tracks.iter().map(|t| t.stored_bytes()).sum();
        assert!(bytes < 1_000_000, "{bytes} 位元組");
        let t = s.track(3).unwrap();
        assert_eq!(t.n_frames(), n);
        assert!(t.raw(0, Joint::LeftAnkle).is_none() && t.raw(n - 1, Joint::LeftAnkle).is_none(), "段外是沒有資料，不是越界");
        assert_eq!(t.raw(7_600, Joint::LeftAnkle), Some([1.0, 2.0, 0.9]));
        // 往前補（先出現在後面的幀）
        let mut u = TrackData::new(9, 100);
        u.set(50, Joint::Nose, 1.0, 1.0, 1.0);
        u.set(10, Joint::Nose, 2.0, 2.0, 1.0);
        assert_eq!(u.span(), 10..51);
        assert_eq!(u.raw(50, Joint::Nose), Some([1.0, 1.0, 1.0]));
        // 寫出讀回一樣
        let d = std::env::temp_dir().join(format!("bm-sparse-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        s.write_to(&d.join("a.bmps")).unwrap();
        let back = PoseStore::read_from(&d.join("a.bmps")).unwrap();
        assert_eq!(back.tracks.len(), 40);
        for (a, b) in back.tracks.iter().zip(&s.tracks) {
            assert!(a.id == b.id && a.span() == b.span() && a.n_frames() == b.n_frames(), "第 {} 人讀回來不一樣", a.id);
            assert!(a.span().all(|f| a.raw(f, Joint::LeftAnkle) == b.raw(f, Joint::LeftAnkle)));
        }
    }

    #[test]
    fn version_1_files_still_load() {
        // 舊格式：每個人存滿 n_frames、沒有 start／span
        let d = std::env::temp_dir().join(format!("bm-v1-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let mut b: Vec<u8> = Vec::new();
        b.extend_from_slice(&MAGIC);
        b.extend_from_slice(&1u32.to_le_bytes());
        b.extend_from_slice(&640u32.to_le_bytes());
        b.extend_from_slice(&480u32.to_le_bytes());
        b.extend_from_slice(&30.0f64.to_le_bytes());
        b.extend_from_slice(&(JOINT_COUNT as u32).to_le_bytes());
        b.extend_from_slice(&3u64.to_le_bytes());
        b.extend_from_slice(&1u32.to_le_bytes());
        for t in [0i64, 33_333, 66_666] {
            b.extend_from_slice(&t.to_le_bytes());
        }
        b.extend_from_slice(&7u32.to_le_bytes());
        for f in 0..3 {
            for j in 0..JOINT_COUNT {
                for c in 0..3 {
                    let v = if f == 1 && j == 0 { [5.0f32, 6.0, 0.8][c] } else { f32::NAN };
                    b.extend_from_slice(&v.to_le_bytes());
                }
            }
        }
        for _ in 0..3 {
            b.extend_from_slice(&f32::NAN.to_le_bytes());
        }
        std::fs::write(d.join("old.bmps"), &b).unwrap();
        let s = PoseStore::read_from(&d.join("old.bmps")).unwrap();
        assert_eq!(s.track(7).unwrap().raw(1, Joint::Nose), Some([5.0, 6.0, 0.8]));
        // 截掉最後一個位元組：報錯，不配置
        std::fs::write(d.join("cut.bmps"), &b[..b.len() - 1]).unwrap();
        assert!(PoseStore::read_from(&d.join("cut.bmps")).is_err());
    }

    /// 檔頭的幀數被改大、或檔案被截斷：回清楚的錯誤，不能讓外掛因配置失敗被殺掉。
    #[test]
    fn inflated_or_truncated_file_is_an_error() {
        let d = std::env::temp_dir().join(format!("bm-ps-{}-{}", std::process::id(), crate::time::unix_now()));
        std::fs::create_dir_all(&d).unwrap();
        let p = d.join("a.bmps");
        let mut st = PoseStore { width: 1280, height: 720, fps: 30.0, times_us: vec![0, 33_333, 66_667], tracks: vec![TrackData::new(1, 3)] };
        st.tracks[0].set_bbox_h(0, 200.0);
        st.tracks[0].set_bbox_h(2, 210.0);
        st.write_to(&p).unwrap();
        assert_eq!(PoseStore::read_from(&p).unwrap().n_frames(), 3);
        let good = std::fs::read(&p).unwrap();
        let mut b = good.clone();
        b[28..36].copy_from_slice(&(1u64 << 40).to_le_bytes());
        std::fs::write(&p, &b).unwrap();
        assert!(PoseStore::read_from(&p).unwrap_err().to_string().contains("檔頭不合理"));
        std::fs::write(&p, &good[..good.len() - 10]).unwrap();
        assert!(PoseStore::read_from(&p).unwrap_err().to_string().contains("不完整"));
    }

    #[test]
    fn roundtrip_and_unseen() {
        let mut s = PoseStore::new(1920, 1080, 60.0, vec![0, 16_667, 33_333]);
        let t = s.track_mut_or_insert(7);
        t.set(1, Joint::LeftAnkle, 100.0, 200.0, 0.9);
        t.set(2, Joint::LeftAnkle, 101.0, 199.0, 0.1);
        t.set_bbox_h(1, 180.0);
        let dir = std::env::temp_dir().join(format!("bmps-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("t.bmps");
        s.write_to(&p).unwrap();
        let r = PoseStore::read_from(&p).unwrap();
        // NaN 不等於 NaN，所以逐位元比對
        let bits = |v: &[f32]| v.iter().map(|x| x.to_bits()).collect::<Vec<_>>();
        assert_eq!((r.width, r.height, r.fps, &r.times_us), (s.width, s.height, s.fps, &s.times_us));
        assert_eq!(bits(&r.tracks[0].kpts), bits(&s.tracks[0].kpts));
        assert_eq!(bits(&r.tracks[0].bbox_h), bits(&s.tracks[0].bbox_h));
        let tr = r.track(7).unwrap();
        assert_eq!(tr.joint(0, Joint::LeftAnkle, 0.3), Obs::Unseen(Unseen::NoData));
        assert_eq!(tr.joint(1, Joint::LeftAnkle, 0.3), Obs::Seen([100.0, 200.0]));
        assert_eq!(tr.joint(2, Joint::LeftAnkle, 0.3), Obs::Unseen(Unseen::LowConfidence));
        assert!(tr.has_lower_body());
        assert_eq!(r.frame_at(20_000), 1);
        assert_eq!(r.frames_between(10_000, 40_000), 1..3);
    }
}
