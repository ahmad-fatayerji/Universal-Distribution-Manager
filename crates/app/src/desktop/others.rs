//! Another program that asks UDM to end, as an installer or the Task Manager may,
//! sends that to its windows, the hidden ones among them. gpui has such a window for
//! its own messages. Left to Windows it would go, and UDM would stay behind frozen,
//! with its data claimed. So the request is taken for what it means: *Quit UDM*.

use futures::channel::mpsc::UnboundedSender;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass};
use windows::Win32::UI::WindowsAndMessaging::{EnumThreadWindows, GetClassNameW, WM_CLOSE, WM_NCDESTROY};
use windows::core::BOOL;

use super::TrayEvent;

/// The class of gpui's window.
const GPUI: &str = "Zed::PlatformWindow";
const SUBCLASS: usize = 1;

struct Search<'a> {
    class: &'a str,
    events: &'a UnboundedSender<TrayEvent>,
    found: bool,
}

/// Call on the thread that runs the message loop, once it does.
pub fn take_requests(events: &UnboundedSender<TrayEvent>) {
    if !take_requests_to(GPUI, events) {
        tracing::warn!("other programs cannot ask the app to end");
    }
}

/// Whether this thread has a window of that class.
fn take_requests_to(class: &str, events: &UnboundedSender<TrayEvent>) -> bool {
    let mut search = Search { class, events, found: false };
    // SAFETY: the search outlives the call, and only its last callback changes it.
    let _ = unsafe { EnumThreadWindows(GetCurrentThreadId(), Some(each), LPARAM((&raw mut search) as isize)) };
    search.found
}

unsafe extern "system" fn each(window: HWND, search: LPARAM) -> BOOL {
    // SAFETY: what `take_requests_to` passes.
    let search = unsafe { &mut *(search.0 as *mut Search) };
    let mut name = [0u16; 64];
    // SAFETY: writes no more than the buffer holds.
    let length = unsafe { GetClassNameW(window, &mut name) }.max(0) as usize;
    if String::from_utf16_lossy(&name[..length]) != search.class {
        return true.into();
    }
    let events = Box::into_raw(Box::new(search.events.clone()));
    // SAFETY: a window of this thread. The sender is freed with the window, or here
    // if the window does not take it.
    unsafe {
        search.found = SetWindowSubclass(window, Some(procedure), SUBCLASS, events as usize).as_bool();
        if !search.found {
            drop(Box::from_raw(events));
        }
    }
    false.into()
}

unsafe extern "system" fn procedure(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    _: usize,
    events: usize,
) -> LRESULT {
    let events = events as *mut UnboundedSender<TrayEvent>;
    // SAFETY: the sender lives until the last message of the window, which frees it
    // and is the last one to come here. Everything else goes on as it was sent.
    unsafe {
        match message {
            WM_CLOSE => {
                let _ = (*events).unbounded_send(TrayEvent::Quit);
                return LRESULT(0);
            }
            WM_NCDESTROY => {
                let _ = RemoveWindowSubclass(window, Some(procedure), SUBCLASS);
                drop(Box::from_raw(events));
            }
            _ => {}
        }
        DefSubclassProc(window, message, wparam, lparam)
    }
}

#[cfg(test)]
mod tests {
    use futures::channel::mpsc;
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DestroyWindow, IsWindow, SendMessageW, WINDOW_EX_STYLE, WS_POPUP,
    };
    use windows::core::w;

    use super::*;

    #[test]
    fn a_request_to_end_is_passed_on_and_the_window_stays() {
        let (sender, mut events) = mpsc::unbounded();
        assert!(!take_requests_to("Static", &sender), "no such window yet");
        // SAFETY: a window of Windows' own class, never shown, on this thread.
        let window = unsafe {
            CreateWindowExW(WINDOW_EX_STYLE(0), w!("Static"), None, WS_POPUP, 0, 0, 0, 0, None, None, None, None)
        }
        .expect("a hidden window");
        assert!(take_requests_to("Static", &sender));
        drop(sender);
        // SAFETY: our own window.
        unsafe { SendMessageW(window, WM_CLOSE, None, None) };
        assert!(unsafe { IsWindow(Some(window)) }.as_bool());
        assert_eq!(events.try_recv().ok(), Some(TrayEvent::Quit));
        // SAFETY: as above.
        unsafe { DestroyWindow(window) }.expect("ours");
        assert!(events.try_recv().is_err_and(|error| error.is_closed()), "nothing holds on to it");
    }
}
