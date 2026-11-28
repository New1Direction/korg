// The same scalar policy used by the live append and offline receipt checks.
#[no_mangle]
#[inline(never)]
pub extern "C" fn korg_valid_time(now: i64, expires: i64) -> u64 {
    (now >= 0 && now < expires) as u64
}
