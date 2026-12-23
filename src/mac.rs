//! Apple Silicon. IOKit Copy/Create objects each own one reference.
//! All opaque references stay on the sampling thread.
mod fans;
mod gpu_freq;

use crate::Thermal;
use core_foundation::{
    array::{CFArray, CFArrayRef},
    base::{CFType, CFTypeRef, TCFType},
    dictionary::{CFDictionary, CFDictionaryRef},
    number::CFNumber,
    string::{CFString, CFStringRef},
};
use objc2_foundation::NSProcessInfo;
use std::{
    borrow::Cow,
    ffi::c_char,
    ptr::null,
    time::{Duration, Instant},
};

#[link(name = "IOKit", kind = "framework")]
unsafe extern "C" {
    fn IOHIDEventSystemClientCreate(allocator: CFTypeRef) -> CFTypeRef;
    fn IOHIDEventSystemClientSetMatching(client: CFTypeRef, filter: CFDictionaryRef);
    fn IOHIDEventSystemClientCopyServices(client: CFTypeRef) -> CFArrayRef;
    fn IOHIDServiceClientCopyProperty(service: CFTypeRef, key: CFStringRef) -> CFTypeRef;
    fn IOHIDServiceClientCopyEvent(
        service: CFTypeRef,
        kind: i32,
        options: i64,
        flags: i32,
    ) -> CFTypeRef;
    fn IOHIDEventGetFloatValue(event: CFTypeRef, field: i32) -> f64;
    fn IOServiceMatching(class: *const c_char) -> CFDictionaryRef;
    fn IOServiceGetMatchingService(port: u32, query: CFDictionaryRef) -> u32;
    fn IORegistryEntryCreateCFProperty(
        entry: u32,
        key: CFStringRef,
        allocator: CFTypeRef,
        options: u32,
    ) -> CFTypeRef;
    fn IOObjectRelease(entry: u32) -> i32;
}

unsafe fn owned(p: CFTypeRef) -> Option<CFType> {
    (!p.is_null()).then(|| unsafe { CFType::wrap_under_create_rule(p) })
}

struct Probe {
    service: CFType,
    battery: bool,
}

pub struct Sensors {
    probes: Vec<Probe>,
    client: Option<CFType>,
    next_scan: Instant,
    gpu: u32,
    clock: Option<gpu_freq::GpuFreq>,
    fans: Option<fans::Fans>,
    stats_key: CFString,
    utilization_key: CFString,
    #[cfg(test)]
    pub battery_reads: std::cell::Cell<usize>,
}

impl Sensors {
    pub fn new() -> Self {
        // SAFETY: IOServiceGetMatchingService consumes the matching dictionary.
        unsafe {
            let query = IOServiceMatching(c"IOAccelerator".as_ptr());
            let gpu = if query.is_null() {
                0
            } else {
                IOServiceGetMatchingService(0, query)
            };
            Self {
                probes: Vec::new(),
                client: None,
                next_scan: Instant::now(),
                gpu,
                clock: gpu_freq::GpuFreq::new(),
                fans: fans::Fans::new(),
                stats_key: CFString::new("PerformanceStatistics"),
                utilization_key: CFString::new("Device Utilization %"),
                #[cfg(test)]
                battery_reads: Default::default(),
            }
        }
    }
    pub fn gpu(&self) -> Option<u8> {
        if self.gpu == 0 {
            return None;
        }
        // SAFETY: This instance owns the IORegistry entry until drop. The
        // dictionary lives through the use of the borrowed counter.
        unsafe {
            let stats = owned(IORegistryEntryCreateCFProperty(
                self.gpu,
                self.stats_key.as_concrete_TypeRef(),
                null(),
                0,
            ))?
            .downcast_into::<CFDictionary>()?;
            let val = stats.find(self.utilization_key.as_CFTypeRef())?;
            let n = CFType::wrap_under_get_rule(*val)
                .downcast_into::<CFNumber>()?
                .to_i32()?;
            (0..=100).contains(&n).then_some(n as u8)
        }
    }

    pub fn gpu_mhz(&mut self) -> Option<u32> {
        self.clock.as_mut()?.sample()
    }

    pub fn reset_gpu_interval(&mut self) {
        if let Some(clock) = &mut self.clock {
            clock.reset();
        }
    }

    fn scan_probes(&mut self) {
        self.probes.clear();
        // SAFETY: The filter selects Apple's temperature usage. Retain each
        // matched service before the owning array drops, and keep its client alive.
        unsafe {
            if self.client.is_none() {
                let Some(client) = owned(IOHIDEventSystemClientCreate(null())) else {
                    return;
                };
                let filter = CFDictionary::from_CFType_pairs(&[
                    (CFString::new("PrimaryUsagePage"), CFNumber::from(0xff00)),
                    (CFString::new("PrimaryUsage"), CFNumber::from(5)),
                ]);
                IOHIDEventSystemClientSetMatching(
                    client.as_CFTypeRef(),
                    filter.as_concrete_TypeRef(),
                );
                self.client = Some(client);
            }
            let Some(client) = &self.client else { return };
            let services = IOHIDEventSystemClientCopyServices(client.as_CFTypeRef());
            if services.is_null() {
                self.client = None;
                return;
            }
            let services: CFArray = CFArray::wrap_under_create_rule(services);
            let product = CFString::new("Product");
            for service in services.iter() {
                let Some(name) = owned(IOHIDServiceClientCopyProperty(
                    *service,
                    product.as_concrete_TypeRef(),
                ))
                .and_then(|p| p.downcast_into::<CFString>()) else {
                    continue;
                };
                let name = Cow::<str>::from(&name);
                let battery = name == "gas gauge battery";
                if !battery
                    && !["PMU tdie", "PMU TP", "pACC MTR Temp", "eACC MTR Temp"]
                        .iter()
                        .any(|prefix| name.starts_with(prefix))
                {
                    continue;
                }
                self.probes.push(Probe {
                    service: CFType::wrap_under_get_rule(*service),
                    battery,
                });
            }
        }
    }

    pub fn thermal(&mut self) -> Thermal {
        let now = Instant::now();
        if now >= self.next_scan {
            self.scan_probes();
            self.next_scan = now + Duration::from_secs(60);
        }
        let pressure =
            objc2::rc::autoreleasepool(|_| NSProcessInfo::processInfo().thermalState().0);
        let mut t = Thermal {
            pressure: usize::try_from(pressure).unwrap_or(4).min(4),
            fan_rpm: self.fans.as_ref().and_then(fans::Fans::sample),
            ..Thermal::default()
        };
        let mut sum = 0.;
        let mut count = 0;
        for value in self.temperatures(false) {
            sum += value;
            count += 1;
            t.hot = Some(t.hot.unwrap_or(0).max(value.round() as u8));
        }
        if count > 0 {
            t.mean = Some((sum / count as f64).round() as u8);
        } else {
            // Recover promptly after a disconnect without scanning on every tick.
            self.next_scan = self.next_scan.min(now + Duration::from_secs(5));
        }
        t
    }

    /// The hottest battery gauge. `thermal` finds the gauges.
    pub fn battery(&self) -> Option<u8> {
        #[cfg(test)]
        self.battery_reads.update(|reads| reads + 1);
        self.temperatures(true)
            .map(|value| value.round() as u8)
            .max()
    }

    fn temperatures(&self, battery: bool) -> impl Iterator<Item = f64> {
        const TEMPERATURE: i32 = 15;
        let probes = self
            .probes
            .iter()
            .filter(move |probe| probe.battery == battery);
        // SAFETY: Each probe owns its service. Read and release a fresh event per sample.
        probes.filter_map(|probe| unsafe {
            let service = probe.service.as_CFTypeRef();
            let event = owned(IOHIDServiceClientCopyEvent(service, TEMPERATURE, 0, 0))?;
            let value = IOHIDEventGetFloatValue(event.as_CFTypeRef(), TEMPERATURE << 16);
            (value > 0. && value < 150.).then_some(value)
        })
    }
}
impl Drop for Sensors {
    fn drop(&mut self) {
        if self.gpu != 0 {
            unsafe {
                IOObjectRelease(self.gpu);
            }
        }
    }
}
