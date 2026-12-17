//! Telling a launch at login from a launch by hand, and starting again without the mark.

use std::ffi::OsString;

use rckeep_lib::launch::{LOGIN_ARG, is_login_launch, without_login};

/// The arguments of a process as the operating system hands them over.
fn args(list: &[&str]) -> Vec<OsString> {
    list.iter().map(OsString::from).collect()
}

#[test]
fn a_launch_is_by_login_only_when_login_follows_the_program_name() {
    assert!(!is_login_launch(&[]));
    assert!(!is_login_launch(&args(&[
        "/Applications/Rckeep.app/rckeep"
    ])));
    assert!(is_login_launch(&args(&["rckeep", LOGIN_ARG])));
    assert!(is_login_launch(&args(&[
        "rckeep", "--other", "--login", "x"
    ])));
    assert!(!is_login_launch(&args(&["rckeep", "--logins", "login"])));
}

#[test]
fn the_program_name_is_never_the_login_mark() {
    assert!(!is_login_launch(&args(&["--login"])));
    assert!(!is_login_launch(&args(&["--login", "--other"])));
    assert_eq!(
        without_login(&args(&["--login", "--login"])),
        args(&["--login"])
    );
}

#[test]
fn starting_again_drops_every_login_mark_and_nothing_else() {
    assert!(without_login(&[]).is_empty());
    assert_eq!(without_login(&args(&["rckeep"])), args(&["rckeep"]));
    assert_eq!(
        without_login(&args(&["rckeep", "--login"])),
        args(&["rckeep"])
    );
    assert_eq!(
        without_login(&args(&["rckeep", "--a", "--login", "b", "--login"])),
        args(&["rckeep", "--a", "b"])
    );
}
