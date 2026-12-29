//! A node next to other users of COM. In a program of its own: the first node of a
//! program settles it for all that follow.
#![cfg(windows)]

mod support;

use std::sync::Arc;

use support::{TestHost, settings};
use udm_network::Node;
use windows::Win32::System::Com::{
    APTTYPE, APTTYPEQUALIFIER, COINIT_MULTITHREADED, CoGetApartmentType, CoInitializeEx, CoUninitialize,
};

/// Whether a thread that never entered COM, like those of the node, can use it.
fn is_there_for_all() -> bool {
    let asked = std::thread::spawn(|| {
        let (mut kind, mut how) = (APTTYPE::default(), APTTYPEQUALIFIER::default());
        // SAFETY: writes the two values.
        unsafe { CoGetApartmentType(&mut kind, &mut how) }.is_ok()
    });
    asked.join().expect("no panic")
}

/// Windows unloads what the node's threads are using as soon as the last one who
/// entered COM leaves it, unless the node holds it too.
#[test]
fn com_outlives_everybody_else_who_uses_it() {
    assert!(!is_there_for_all(), "nobody has entered yet");
    // Somebody else's, which threads that never entered find and rely on.
    // SAFETY: left again below, on the same thread.
    unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.ok().expect("entered");
    let node = Node::start([1; 32], settings(), Arc::new(TestHost::default())).expect("started");
    // SAFETY: entered above.
    unsafe { CoUninitialize() };
    assert!(is_there_for_all());
    node.stop();
    drop(node);
    assert!(is_there_for_all(), "a question to Windows may outlive the node");
}
