//! GPU performance-state residency, sampled once per monitor interval.
use super::{IOObjectRelease, IORegistryEntryCreateCFProperty, IOServiceMatching, owned};
use core_foundation::{
    array::CFArray,
    base::{CFType, CFTypeRef, TCFType},
    data::CFData,
    dictionary::{CFDictionary, CFDictionaryRef},
    string::{CFString, CFStringRef},
};
use std::{ffi::c_char, ptr::null};

#[link(name = "IOKit", kind = "framework")]
unsafe extern "C" {
    fn IORegistryEntryFromPath(port: u32, path: *const c_char) -> u32;
}

#[link(name = "IOReport")]
unsafe extern "C" {
    fn IOReportCopyChannelsWithID(matching: CFTypeRef, id: u64, options: CFTypeRef) -> CFTypeRef;
    fn IOReportCreateSubscription(
        allocator: CFTypeRef,
        requested: CFTypeRef,
        subscribed: *mut CFTypeRef,
        options: u64,
        reserved: CFTypeRef,
    ) -> CFTypeRef;
    fn IOReportCreateSamples(sub: CFTypeRef, channels: CFTypeRef, options: CFTypeRef) -> CFTypeRef;
    fn IOReportChannelGetChannelName(channel: CFDictionaryRef) -> CFStringRef;
    fn IOReportStateGetCount(channel: CFDictionaryRef) -> i32;
    fn IOReportStateGetNameForIndex(channel: CFDictionaryRef, index: i32) -> CFStringRef;
    fn IOReportStateGetResidency(channel: CFDictionaryRef, index: i32) -> i64;
}

type Counters = [u64; 32];

// sgx perf-states is an array of (Hz, mV) pairs. Require OFF at index zero,
// followed by increasing frequencies, so unrelated layouts can't yield clocks.
fn frequencies(data: &[u8]) -> Option<Vec<u32>> {
    if !data.len().is_multiple_of(8) || !(2..=32).contains(&(data.len() / 8)) {
        return None;
    }
    let hz: Vec<_> = data
        .chunks_exact(8)
        .map(|p| u32::from_le_bytes(p[..4].try_into().unwrap()))
        .collect();
    (hz[0] == 0 && hz[1] >= 1_000_000 && hz.windows(2).all(|w| w[0] < w[1])).then_some(hz)
}

fn active_mhz(hz: &[u32], last: Counters, now: Counters) -> Option<u32> {
    let (mut weighted, mut active) = (0u128, 0u128);
    for (i, (current, before)) in now.into_iter().zip(last).enumerate() {
        let ticks = u128::from(current.checked_sub(before)?);
        // GPUPH may include unused slots after the last supported P-state.
        if i > 0 && ticks > 0 {
            weighted += ticks * u128::from(*hz.get(i)?);
            active += ticks;
        }
    }
    let scale = active * 1_000_000;
    (scale != 0).then(|| ((weighted + scale / 2) / scale) as u32)
}

pub(super) struct GpuFreq {
    subscription: CFType,
    channels: CFType,
    key: CFString,
    hz: Vec<u32>,
    previous: Option<Counters>,
}

impl GpuFreq {
    pub(super) fn new() -> Option<Self> {
        // SAFETY: The registry entry is released after copying its property. Each
        // IOReport Copy/Create result and its subscribed channel list own one reference.
        unsafe {
            let gpu = IORegistryEntryFromPath(0, c"IODeviceTree:/arm-io/sgx".as_ptr());
            if gpu == 0 {
                return None;
            }
            let table = owned(IORegistryEntryCreateCFProperty(
                gpu,
                CFString::new("perf-states").as_concrete_TypeRef(),
                null(),
                0,
            ));
            IOObjectRelease(gpu);
            let hz = frequencies(&table?.downcast_into::<CFData>()?)?;
            // A group query enumerates every reporter. Ask only the GPU driver
            // for GPUPH. The matching dictionary remains caller-owned.
            let accelerator = owned(IOServiceMatching(c"IOAccelerator".as_ptr()).cast())?;
            let requested = owned(IOReportCopyChannelsWithID(
                accelerator.as_CFTypeRef(),
                u64::from_be_bytes(*b"\0\0\0GPUPH"),
                null(),
            ))?;
            let mut list = null();
            let sub = owned(IOReportCreateSubscription(
                null(),
                requested.as_CFTypeRef(),
                &mut list,
                0,
                null(),
            ));
            let channels = owned(list)?;
            let mut gpu = Self {
                subscription: sub?,
                channels,
                key: CFString::new("IOReportChannels"),
                hz,
                previous: None,
            };
            gpu.previous = Some(gpu.read()?);
            Some(gpu)
        }
    }

    fn read(&self) -> Option<Counters> {
        // SAFETY: The retained subscription and list were created together. The
        // sample stays alive while accessing the channel and borrowed state names.
        unsafe {
            let sample = owned(IOReportCreateSamples(
                self.subscription.as_CFTypeRef(),
                self.channels.as_CFTypeRef(),
                null(),
            ))?
            .downcast_into::<CFDictionary>()?;
            let list = CFType::wrap_under_get_rule(*sample.find(self.key.as_CFTypeRef())?)
                .downcast_into::<CFArray>()?;
            if list.len() != 1 {
                return None;
            }
            let channel =
                CFType::wrap_under_get_rule(*list.get(0)?).downcast_into::<CFDictionary>()?;
            let ch = channel.as_concrete_TypeRef();
            let n = usize::try_from(IOReportStateGetCount(ch)).ok()?;
            let mut ticks = [0; 32];
            if n < self.hz.len() || n > ticks.len() {
                return None;
            }
            if self.previous.is_none() {
                let name = |s: CFStringRef| {
                    (!s.is_null()).then(|| CFString::wrap_under_get_rule(s).to_string())
                };
                if name(IOReportChannelGetChannelName(ch))? != "GPUPH"
                    || name(IOReportStateGetNameForIndex(ch, 0))? != "OFF"
                {
                    return None;
                }
                for i in 1..n {
                    if name(IOReportStateGetNameForIndex(ch, i as i32))? != format!("P{i}") {
                        return None;
                    }
                }
            }
            for (i, tick) in ticks[..n].iter_mut().enumerate() {
                *tick = u64::try_from(IOReportStateGetResidency(ch, i as i32)).ok()?;
            }
            Some(ticks)
        }
    }

    pub(super) fn reset(&mut self) {
        self.previous = None;
    }

    pub(super) fn sample(&mut self) -> Option<u32> {
        let prev = self.previous;
        self.previous = self.read();
        active_mhz(&self.hz, prev?, self.previous?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validate_gpu_table() {
        let bytes = |rates: &[u32]| {
            rates
                .iter()
                .flat_map(|v| u64::from(*v).to_le_bytes())
                .collect::<Vec<_>>()
        };
        assert_eq!(frequencies(&[]), None);
        assert_eq!(frequencies(&[0; 15]), None);
        assert_eq!(frequencies(&bytes(&[0, 502_000])), None);
        assert_eq!(frequencies(&bytes(&[0, 502_000_000, 480_000_000])), None);
        assert_eq!(
            frequencies(&bytes(&[0, 502_000_000])),
            Some(vec![0, 502_000_000])
        );
    }

    #[test]
    fn gpu_active_time_only() {
        let hz = &[0, 502_000_000, 1_266_000_000];
        let prev = [10; 32];
        let mut now = prev;
        now[0] += 100;
        assert_eq!(active_mhz(hz, prev, now), None);
        now[1] += 1;
        now[2] += 3;
        assert_eq!(active_mhz(hz, prev, now), Some(1075));
        now[3] += 1;
        assert_eq!(active_mhz(hz, prev, now), None);
        now[3] = 10;
        now[2] = 0;
        assert_eq!(active_mhz(hz, prev, now), None);
    }
}
