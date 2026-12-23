//! Oddawanie systemowi pamięci po zamkniętej stronie.

/// Leży na końcu `Page`, więc znika po wszystkich jej danych.
pub struct Trim;

impl Drop for Trim {
    fn drop(&mut self) {
        // glibc zatrzymuje zwolnioną pamięć na zapas, czasem kilkadziesiąt megabajtów po jednej stronie.
        #[cfg(all(target_os = "linux", target_env = "gnu"))]
        {
            unsafe extern "C" {
                fn malloc_trim(pad: usize) -> i32;
            }
            // SAFETY: funkcja glibc bezpieczna dla wątków, nie rusza przydzielonych bloków.
            unsafe { malloc_trim(0) };
        }
    }
}
