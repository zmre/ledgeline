//! `eprintln!` for an app that outlives whoever reads its errors.

/// [`std::eprintln!`], but nothing happens when stderr can't be written to: the
/// terminal the app was started from is closed, or the program that read it has
/// ended. Std's panics then, in the middle of whatever wanted to say something.
///
/// The apps' crates take this one in place of std's, at the top of each:
/// `#[macro_use(eprintln)] extern crate ledgeline_core;`.
#[macro_export]
macro_rules! eprintln {
    ($($said:tt)*) => {{
        use ::std::io::Write as _;
        // One write, so a line isn't broken up by another program's.
        let line = ::std::format!("{}\n", ::std::format_args!($($said)*));
        let _ = ::std::io::stderr().write_all(line.as_bytes());
    }};
}
