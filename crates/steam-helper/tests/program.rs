//! The finished program, started with admin rights as the tests are. What it does
//! without them is tried where the app starts it: app/src/steam.rs.
#![cfg(windows)]

use std::process::Command;

fn said(args: &[&str]) -> String {
    let done = Command::new(env!("CARGO_BIN_EXE_rgb-steam"))
        .args(args)
        .output()
        .unwrap();
    assert!(done.status.success(), "{:?}", done.status);
    String::from_utf8(done.stdout).unwrap()
}

#[test]
fn it_refuses_to_run_as_admin() {
    // First of all, whatever it is given.
    assert_eq!(said(&[]), "failed admin\n");
    assert_eq!(said(&[r"C:\Windows"]), "failed admin\n");
}
