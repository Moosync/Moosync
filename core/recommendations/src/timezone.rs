#[cfg(unix)]
#[tracing::instrument(level = "trace", skip_all)]
pub(crate) fn local_timezone_offset_minutes() -> i32 {
    #[repr(C)]
    struct CTm {
        tm_sec: i32,
        tm_min: i32,
        tm_hour: i32,
        tm_mday: i32,
        tm_mon: i32,
        tm_year: i32,
        tm_wday: i32,
        tm_yday: i32,
        tm_isdst: i32,
        tm_gmtoff: isize,
        tm_zone: *const u8,
    }

    unsafe extern "C" {
        fn time(t: *mut i64) -> i64;
        fn localtime_r(timep: *const i64, result: *mut CTm) -> *mut CTm;
    }

    let mut now = 0_i64;
    let mut local = CTm {
        tm_sec: 0,
        tm_min: 0,
        tm_hour: 0,
        tm_mday: 0,
        tm_mon: 0,
        tm_year: 0,
        tm_wday: 0,
        tm_yday: 0,
        tm_isdst: 0,
        tm_gmtoff: 0,
        tm_zone: std::ptr::null(),
    };
    unsafe {
        time(&mut now);
        if localtime_r(&now, &mut local).is_null() {
            return 0;
        }
    }
    ((local.tm_gmtoff / 60) as i32).clamp(-720, 840)
}

#[cfg(windows)]
#[tracing::instrument(level = "trace", skip_all)]
pub(crate) fn local_timezone_offset_minutes() -> i32 {
    #[repr(C)]
    struct SystemTime {
        year: u16,
        month: u16,
        day_of_week: u16,
        day: u16,
        hour: u16,
        minute: u16,
        second: u16,
        milliseconds: u16,
    }

    #[repr(C)]
    struct TimeZoneInformation {
        bias: i32,
        standard_name: [u16; 32],
        standard_date: SystemTime,
        standard_bias: i32,
        daylight_name: [u16; 32],
        daylight_date: SystemTime,
        daylight_bias: i32,
    }

    unsafe extern "system" {
        fn GetTimeZoneInformation(lp_time_zone_information: *mut TimeZoneInformation) -> u32;
    }

    let mut info = unsafe { std::mem::zeroed::<TimeZoneInformation>() };
    let zone_id = unsafe { GetTimeZoneInformation(&mut info) };
    let extra_bias = match zone_id {
        1 => info.standard_bias,
        2 => info.daylight_bias,
        _ => 0,
    };
    (-(info.bias + extra_bias)).clamp(-720, 840)
}

#[cfg(not(any(unix, windows)))]
#[tracing::instrument(level = "trace", skip_all)]
pub(crate) fn local_timezone_offset_minutes() -> i32 { 0 }
