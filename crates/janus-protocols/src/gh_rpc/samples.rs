//! GH G payload, following gh-rpc/src/frame_decoder.rs. Delta history
//! starts at zero per complete G parameter, never at a transport boundary.
use super::GhRpcError::{self, InvalidSample, Limit};
#[derive(Clone, Default, Debug, PartialEq, Eq)]
pub struct Sample {
    pub header: u16,
    pub frame_cnt: u32,
    pub id: Option<u8>,
    pub timestamp: Option<u64>,
    pub slot_cfg: Option<u32>,
    pub rawdata: Vec<i32>,
    pub ipd_pa: Vec<i32>,
    pub gs: Vec<i32>,
    pub flags: Vec<u32>,
    pub algo: Vec<i32>,
    pub agc_info: Vec<(u32, u32)>,
}
impl Sample {
    pub fn fields(&self) -> Vec<(String, f64)> {
        let mut result = vec![];
        for (name, data) in [("rawdata", &self.rawdata), ("ipd_pa", &self.ipd_pa)] {
            for (i, v) in data.iter().enumerate() {
                result.push((format!("{name}[{i}]"), *v as f64))
            }
        }
        for (i, v) in self.gs.iter().take(3).enumerate() {
            result.push((format!("acc[{i}]"), (*v as i16) as f64))
        }
        result
    }
}
struct Reader<'a>(&'a [u8]);
impl Reader<'_> {
    #[cfg(not(feature = "gh-rpc-pre-vendor"))]
    fn read(&mut self) -> Result<i32, GhRpcError> {
        use legacy_gh_rpc::frame_decoder::{varint_decode, zigzag_decode};
        let mut pos = 0;
        let value = varint_decode(self.0, &mut pos).map_err(|_| InvalidSample)?;
        // Upstream truncates the fifth byte to four bits; reject overflow.
        if pos == 5 && self.0[4] > 15 {
            return Err(InvalidSample);
        }
        self.0 = &self.0[pos..];
        Ok(zigzag_decode(value))
    }
    #[cfg(feature = "gh-rpc-pre-vendor")]
    fn read(&mut self) -> Result<i32, GhRpcError> {
        let mut v = 0u32;
        for shift in (0..=28).step_by(7) {
            let (&b, rest) = self.0.split_first().ok_or(InvalidSample)?;
            self.0 = rest;
            if shift == 28 && b > 15 {
                return Err(InvalidSample);
            }
            v |= ((b & 127) as u32) << shift;
            if b < 128 {
                return Ok((v >> 1) as i32 ^ -((v & 1) as i32));
            }
        }
        Err(InvalidSample)
    }
    fn count(&mut self, max: usize) -> Result<usize, GhRpcError> {
        let n = self.read()? as usize;
        if n > max { Err(Limit) } else { Ok(n) }
    }
    fn deltas(&mut self, last: &mut [i32]) -> Result<Vec<i32>, GhRpcError> {
        let n = self.count(last.len())?;
        for x in &mut last[..n] {
            *x = x.wrapping_add(self.read()?);
        }
        Ok(last[..n].to_vec())
    }
}
pub(super) fn decode(bytes: &[u8]) -> Result<Vec<Sample>, GhRpcError> {
    let mut r = Reader(bytes);
    let mut raw = [0; 32];
    let mut phy = [0; 32];
    let mut gs = [0; 6];
    let mut flags = [0; 32];
    let mut ts = 0u64;
    let mut frames = vec![];
    while !r.0.is_empty() {
        let h = r.read()?;
        if !(0..=1023).contains(&h) {
            return Err(InvalidSample);
        }
        let mut s = Sample {
            header: h as u16,
            ..Default::default()
        };
        if h & 1 != 0 {
            s.rawdata = r.deltas(&mut raw)?;
        }
        if h & 2 != 0 {
            s.ipd_pa = r.deltas(&mut phy)?;
        }
        if h & 4 != 0 {
            s.gs = r.deltas(&mut gs)?;
        }
        if h & 8 != 0 {
            s.flags = r
                .deltas(&mut flags)?
                .into_iter()
                .map(|v| v as u32)
                .collect();
        } else if let Some(prev) = frames.last() {
            let prev: &Sample = prev;
            s.flags.clone_from(&prev.flags);
        }
        if h & 16 != 0 {
            for _ in 0..r.count(32)? {
                s.algo.push(r.read()?);
            }
        } else if let Some(prev) = frames.last() {
            s.algo.clone_from(&prev.algo);
        }
        if h & 32 != 0 {
            for _ in 0..r.count(32)? {
                s.agc_info.push((r.read()? as u32, 0));
            }
            for pair in &mut s.agc_info {
                pair.1 = r.read()? as u32;
            }
        } else if let Some(prev) = frames.last() {
            s.agc_info.clone_from(&prev.agc_info);
        }
        if h & 64 != 0 {
            let lo = r.read()? as u32 as u64;
            let hi = r.read()? as u32 as u64;
            ts = ts.wrapping_add(lo | (hi << 32));
            s.timestamp = Some(ts);
        }
        // Mandatory even when FRAMEID_EN is clear in the reference decoder.
        s.frame_cnt = r.read()? as u32;
        if h & 256 != 0 {
            s.id = Some(r.read()?.try_into().map_err(|_| InvalidSample)?);
        }
        if h & 512 != 0 {
            s.slot_cfg = Some(r.read()? as u32);
        }
        frames.push(s);
    }
    if frames.is_empty() {
        return Err(InvalidSample);
    }
    Ok(frames)
}
