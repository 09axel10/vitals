//! Vendor-neutral GPU readings straight from the Windows graphics kernel, as in
//! Task Manager. Used for AMD and Intel graphics.
use crate::sensors::{from_wide, Gpu};
use std::time::Instant;
use windows::Wdk::Graphics::Direct3D::*;
use windows::Win32::Foundation::LUID;

pub struct AnyGpu {
    adapter: u32,
    luid: LUID,
    name: String,
    nodes: u32,
    segments: u32,
    mem_total: u64,
    mem_shared: bool,
    /// Busy time of each engine (3D, copy, video...) at the last sample.
    prev: Option<(Vec<i64>, Instant)>,
}

unsafe fn adapter_info<T>(adapter: u32, kind: KMTQUERYADAPTERINFOTYPE, data: &mut T) -> bool {
    let mut q = D3DKMT_QUERYADAPTERINFO {
        hAdapter: adapter,
        Type: kind,
        pPrivateDriverData: (data as *mut T).cast(),
        PrivateDriverDataSize: size_of::<T>() as u32,
    };
    D3DKMTQueryAdapterInfo(&mut q).0 >= 0
}

unsafe fn stats(luid: LUID, kind: D3DKMT_QUERYSTATISTICS_TYPE, id: u32) -> Option<D3DKMT_QUERYSTATISTICS_RESULT> {
    let mut q: D3DKMT_QUERYSTATISTICS = std::mem::zeroed();
    q.Type = kind;
    q.AdapterLuid = luid;
    // Same place in the union as QuerySegment.
    q.Anonymous.QueryNode = D3DKMT_QUERYSTATISTICS_QUERY_NODE { NodeId: id };
    // Declared const, but Windows writes the result into it.
    (D3DKMTQueryStatistics(&raw mut q).0 >= 0).then_some(q.QueryResult)
}

impl AnyGpu {
    pub fn open() -> Option<Self> {
        unsafe {
            let mut list = [D3DKMT_ADAPTERINFO::default(); 16];
            let mut e = D3DKMT_ENUMADAPTERS2 { NumAdapters: list.len() as u32, pAdapters: list.as_mut_ptr() };
            if D3DKMTEnumAdapters2(&mut e).0 < 0 {
                return None;
            }
            // The real GPU with the most memory of its own: a graphics card before integrated graphics.
            let mut best: Option<(D3DKMT_ADAPTERINFO, D3DKMT_SEGMENTSIZEINFO)> = None;
            for a in &list[..(e.NumAdapters as usize).min(list.len())] {
                const RENDERS: u32 = 1;
                const SOFTWARE: u32 = 4;
                let mut flags = 0u32;
                let mut size = D3DKMT_SEGMENTSIZEINFO::default();
                let real = adapter_info(a.hAdapter, KMTQAITYPE_ADAPTERTYPE, &mut flags)
                    && adapter_info(a.hAdapter, KMTQAITYPE_GETSEGMENTSIZE, &mut size)
                    && flags & RENDERS != 0
                    && flags & SOFTWARE == 0;
                let better = match &best {
                    Some((_, b)) => size.DedicatedVideoMemorySize > b.DedicatedVideoMemorySize,
                    None => true,
                };
                let unused = if real && better { best.replace((*a, size)).map(|b| b.0) } else { Some(*a) };
                if let Some(u) = unused {
                    let _ = D3DKMTCloseAdapter(&D3DKMT_CLOSEADAPTER { hAdapter: u.hAdapter });
                }
            }
            let (a, size) = best?;
            let mut reg: D3DKMT_ADAPTERREGISTRYINFO = std::mem::zeroed();
            adapter_info(a.hAdapter, KMTQAITYPE_ADAPTERREGISTRYINFO, &mut reg);
            let info = stats(a.AdapterLuid, D3DKMT_QUERYSTATISTICS_ADAPTER, 0)?.AdapterInformation;
            // Integrated graphics reserve little and borrow the rest from system memory.
            let mem_shared = size.DedicatedVideoMemorySize <= 1 << 30;
            let borrowed = if mem_shared { size.SharedSystemMemorySize } else { 0 };
            Some(AnyGpu {
                adapter: a.hAdapter,
                luid: a.AdapterLuid,
                name: from_wide(&reg.AdapterString),
                nodes: info.NodeCount,
                segments: info.NbSegments,
                mem_total: size.DedicatedVideoMemorySize + borrowed,
                mem_shared,
                prev: None,
            })
        }
    }

    pub fn sample(&mut self, g: &mut Gpu) {
        unsafe {
            if g.name.is_empty() {
                g.name = self.name.clone();
                g.mem_total = self.mem_total;
                g.mem_shared = self.mem_shared;
            }
            let now = Instant::now();
            let busy: Vec<i64> = (0..self.nodes)
                .map(|n| {
                    stats(self.luid, D3DKMT_QUERYSTATISTICS_NODE, n)
                        .map_or(0, |r| r.NodeInformation.GlobalInformation.RunningTime)
                })
                .collect();
            if let Some((old, t)) = &self.prev {
                // Usage is that of the busiest engine. Times are in 100 ns units.
                let span = (now - *t).as_secs_f64() * 1e7;
                let most = busy.iter().zip(old).map(|(a, b)| a - b).max().unwrap_or(0);
                if span > 0.0 {
                    let usage = (most as f64 / span * 100.0).clamp(0.0, 100.0) as f32;
                    g.usage = Some(usage);
                    g.history.push(usage);
                }
            }
            self.prev = Some((busy, now));

            g.mem_used = (0..self.segments)
                .filter_map(|s| stats(self.luid, D3DKMT_QUERYSTATISTICS_SEGMENT, s))
                .map(|r| r.SegmentInformation)
                .filter(|s| self.mem_shared || s.Aperture == 0)
                .map(|s| s.BytesResident)
                .sum();

            // Drivers leave what they don't report at zero, common for integrated graphics.
            let some = |v: u32| (v > 0).then_some(v);
            let mut p = D3DKMT_ADAPTER_PERFDATA::default();
            if adapter_info(self.adapter, KMTQAITYPE_ADAPTERPERFDATA, &mut p) {
                g.temp = some(p.Temperature).map(|t| t as f32 / 10.0);
                g.power_percent = some(p.Power).map(|t| t as f32 / 10.0);
                g.fan_rpm = some(p.FanRPM);
            }
            let mut n = D3DKMT_NODE_PERFDATA::default();
            if adapter_info(self.adapter, KMTQAITYPE_NODEPERFDATA, &mut n) {
                g.mhz = some((n.Frequency / 1_000_000) as u32);
            }
        }
    }
}
