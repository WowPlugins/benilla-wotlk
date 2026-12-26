//! Same job as `crates/benilla/build.rs`: stamp the commit this .so was built from. See
//! `benilla-buildstamp` for the rule, and the `benilla` launcher for why the stamp lives in a
//! thin shim rather than in `benilla-app` directly -- that reasoning applies identically to this
//! entry point, so it is duplicated here rather than shared, same as the desktop shim. The
//! desktop shim's Windows stack-reserve link arg does not come along: it is `bins`-only, and
//! Android's main thread carries the JVM's own reserve.

fn main() {
    benilla_buildstamp::emit();
}
