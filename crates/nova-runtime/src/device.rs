//! `device` module: `device.cpu()`, `device.cuda(i)`, `device.gpux(i)`,
//! `device.count(kind)`, `device.info()`.

use crate::accel::{self, Kind};
use crate::string::{as_str, new_str, NStr};

pub struct Device {
    /// 0 = cpu, otherwise `Kind::code()`
    pub kind: u8,
    pub index: i64,
}

fn kind_of(name: &str) -> Option<Option<Kind>> {
    match name {
        "cpu" => Some(None),
        "cuda" | "gpu" => Some(Some(Kind::Cuda)),
        "gpux" => Some(Some(Kind::Gpux)),
        _ => None,
    }
}

/// kind: 0 cpu, 1 cuda, 2 gpux. Fails clearly when the device is unusable.
#[no_mangle]
pub extern "C" fn nova_device_new(kind: i32, index: i64) -> *mut Device {
    if let Some(k) = Kind::from_code(kind as u8) {
        if let Err(e) = accel::status(k) {
            crate::fatal(&format!("device.{}({index}) is not available: {e}", k.name()));
        }
        let n = accel::device_count(k) as i64;
        if index < 0 || index >= n {
            crate::fatal(&format!("device.{}({index}): there {} {n} {} device{}", k.name(), if n == 1 { "is" } else { "are" }, k.name(), if n == 1 { "" } else { "s" }));
        }
        let env = if k == Kind::Cuda { "NOVA_CUDA_DEVICE" } else { "NOVA_GPUX_DEVICE" };
        let selected = std::env::var(env).ok().and_then(|v| v.parse().ok()).unwrap_or(0i64);
        if index != selected {
            crate::fatal(&format!(
                "device.{}({index}): this process uses {} device {selected}; multi-device programs are not supported yet (set {env}={index})",
                k.name(),
                k.name()
            ));
        }
    }
    crate::gc::new_native(Device { kind: kind as u8, index }, crate::gc::trace_nothing)
}

#[no_mangle]
pub unsafe extern "C" fn nova_device_count(kind: *const NStr) -> i64 {
    match kind_of(as_str(kind)) {
        Some(None) => 1,
        Some(Some(k)) => accel::device_count(k) as i64,
        None => crate::fatal(&format!("device.count: unknown device kind `{}` (cpu, cuda, gpux)", as_str(kind))),
    }
}

#[no_mangle]
pub unsafe extern "C" fn nova_device_available(kind: *const NStr) -> bool {
    match kind_of(as_str(kind)) {
        Some(None) => true,
        Some(Some(k)) => accel::status(k).is_ok(),
        None => false,
    }
}

#[no_mangle]
pub unsafe extern "C" fn nova_device_name(d: *const Device) -> *const NStr {
    let d = &*d;
    match Kind::from_code(d.kind) {
        None => new_str(&format!("cpu ({})", crate::planner::hardware().cpu_model)),
        Some(k) => new_str(&format!("{}:{} ({})", k.name(), d.index, accel::device_name(k, d.index as usize).unwrap_or_default())),
    }
}

#[no_mangle]
pub extern "C" fn nova_device_info() -> *const NStr {
    new_str(&format!("{}\n{}", crate::planner::hardware_summary(), crate::planner::devices_summary()))
}
