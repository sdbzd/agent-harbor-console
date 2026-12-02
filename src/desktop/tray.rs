//! Native notification-area worker. GetMessageW blocks when idle: no timer,
//! polling loop or external process. A hidden top-level window receives
//! Explorer's TaskbarCreated broadcast (a message-only window would not).
use super::{Action, Status};
use crate::kernel::{i18n, repaint::Repaint};
use std::sync::{Arc, atomic::{AtomicBool, Ordering}, mpsc};
use std::thread::{self, JoinHandle};
use std::time::Duration;
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::{Shell::*, WindowsAndMessaging::*};
const TRAY_MSG: u32 = WM_APP + 1;
const UPDATE_MSG: u32 = WM_APP + 2;
const OPEN: usize = 1; const START: usize = 2; const RESTART: usize = 3;
const STOP: usize = 4; const EXIT: usize = 5;
fn wide(s: &str) -> Vec<u16> { s.encode_utf16().chain(Some(0)).collect() }

#[derive(Clone, Copy, PartialEq, Eq)]
struct MenuState { status: Status, can_start: bool, can_stop: bool, english: bool }
impl MenuState {
    fn bits(self) -> usize {
        let status = match self.status { Status::Ready => 0, Status::Busy => 1, Status::Warning => 2, Status::Offline => 3 };
        status | ((self.can_start as usize)<<2) | ((self.can_stop as usize)<<3) | ((self.english as usize)<<4)
    }
    fn from_bits(bits: usize) -> Self {
        Self { status: match bits & 3 { 0 => Status::Ready, 1 => Status::Busy, 2 => Status::Warning, _ => Status::Offline },
            can_start: bits&4 != 0, can_stop: bits&8 != 0, english: bits&16 != 0 }
    }
    fn text(self, zh: &'static str, en: &'static str) -> &'static str { if self.english { en } else { zh } }
    fn tooltip(self) -> &'static str {
        match self.status {
            Status::Ready => self.text("Agent Harbor · 网关正常", "Agent Harbor · Gateway ready"),
            Status::Busy => self.text("Agent Harbor · 服务操作中", "Agent Harbor · Service operation"),
            Status::Warning => self.text("Agent Harbor · 状态待确认", "Agent Harbor · Check Gateway status"),
            Status::Offline => self.text("Agent Harbor · 未连接", "Agent Harbor · Disconnected"),
        }
    }
}
struct State {
    tx: mpsc::Sender<Action>, repaint: Repaint, available: Arc<AtomicBool>,
    menu: MenuState, taskbar_created: u32, icons: [HICON;3],
}
impl State {
    fn send(&self, action: Action) { if self.tx.send(action).is_ok() { (self.repaint)(); } }
    unsafe fn notify(&self, hwnd: HWND, message: u32) -> bool {
        let mut n: NOTIFYICONDATAW = std::mem::zeroed();
        n.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
        n.hWnd = hwnd; n.uID = 1; n.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP;
        n.uCallbackMessage = TRAY_MSG;
        n.hIcon = self.icons[match self.menu.status { Status::Ready => 0, Status::Busy | Status::Warning => 1, Status::Offline => 2 }];
        for (dst,src) in n.szTip.iter_mut().zip(self.menu.tooltip().encode_utf16()).take(127) { *dst = src; }
        Shell_NotifyIconW(message, &n) != 0
    }
    fn report_available(&self, ok: bool) {
        if self.available.swap(ok, Ordering::AcqRel) != ok { (self.repaint)(); }
    }
    unsafe fn add(&self, hwnd: HWND) {
        self.report_available(self.notify(hwnd,NIM_ADD));
    }
}
// Copy the menu state before calling a nested native message loop. Never hold a
// Rust reference into mutable WindowProc state across TrackPopupMenu.
unsafe fn show_menu(hwnd: HWND, state: *mut State) {
    let snapshot = (*state).menu;
    let menu = CreatePopupMenu();
    if menu.is_null() { return; }
    let item = |id,name: &str,enabled| {
        let label = wide(name);
        AppendMenuW(menu, MF_STRING | if enabled { MF_ENABLED } else { MF_GRAYED }, id,label.as_ptr());
    };
    item(OPEN,snapshot.text("打开控制台","Open Console"),true);
    AppendMenuW(menu,MF_SEPARATOR,0,std::ptr::null());
    item(START,snapshot.text("启动后端","Start Gateway"),snapshot.can_start);
    item(RESTART,snapshot.text("重启后端","Restart Gateway"),snapshot.can_stop);
    item(STOP,snapshot.text("强制停止","Force stop Gateway"),snapshot.can_stop);
    AppendMenuW(menu,MF_SEPARATOR,0,std::ptr::null());
    item(EXIT,snapshot.text("退出控制台","Exit Console"),true);
    let mut point: POINT = std::mem::zeroed();
    if GetCursorPos(&mut point) != 0 {
        SetForegroundWindow(hwnd);
        let selected = TrackPopupMenu(menu,TPM_RETURNCMD|TPM_NONOTIFY|TPM_RIGHTBUTTON,point.x,point.y,0,hwnd,std::ptr::null());
        PostMessageW(hwnd,WM_NULL,0,0);
        if IsWindow(hwnd) != 0 {
            let current = (*state).menu;
            match selected as usize {
                OPEN => (*state).send(Action::Open),
                START if current.can_start => (*state).send(Action::Start),
                RESTART if current.can_stop => (*state).send(Action::Restart),
                STOP if current.can_stop => (*state).send(Action::Stop),
                EXIT => (*state).send(Action::Exit),
                _ => {}
            }
        }
    }
    DestroyMenu(menu);
}
unsafe extern "system" fn wndproc(hwnd: HWND,msg:u32,w:WPARAM,l:LPARAM)->LRESULT {
    if msg == WM_NCCREATE {
        let create = &*(l as *const CREATESTRUCTW);
        SetWindowLongPtrW(hwnd,GWLP_USERDATA,create.lpCreateParams as isize);
        return 1;
    }
    let ptr = GetWindowLongPtrW(hwnd,GWLP_USERDATA) as *mut State;
    if ptr.is_null() { return DefWindowProcW(hwnd,msg,w,l); }
    if (*ptr).taskbar_created != 0 && msg == (*ptr).taskbar_created {
        (*ptr).add(hwnd); return 0;
    }
    match msg {
        TRAY_MSG => {
            match l as u32 {
                WM_LBUTTONDBLCLK => (*ptr).send(Action::Open),
                WM_RBUTTONUP | WM_CONTEXTMENU => show_menu(hwnd,ptr),
                _ => {}
            } 0
        }
        UPDATE_MSG => {
            (*ptr).menu = MenuState::from_bits(w);
            if !(*ptr).available.load(Ordering::Acquire) || !(*ptr).notify(hwnd,NIM_MODIFY) { (*ptr).add(hwnd); }
            0
        }
        WM_CLOSE => { DestroyWindow(hwnd); 0 }
        WM_DESTROY => {
            (*ptr).notify(hwnd,NIM_DELETE); (*ptr).report_available(false); PostQuitMessage(0); 0
        }
        WM_NCDESTROY => { SetWindowLongPtrW(hwnd,GWLP_USERDATA,0); DefWindowProcW(hwnd,msg,w,l) }
        _ => DefWindowProcW(hwnd,msg,w,l),
    }
}
pub struct Tray {
    hwnd:isize, rx:mpsc::Receiver<Action>, available:Arc<AtomicBool>,
    last:Option<MenuState>, worker:Option<JoinHandle<()>>,
}
impl Tray {
    pub fn new(repaint:Repaint)->Result<Self,String> {
        let (tx,rx)=mpsc::channel();
        let (ready_tx,ready_rx)=mpsc::sync_channel(1);
        let available=Arc::new(AtomicBool::new(false)); let shared=available.clone();
        let english=!i18n::is_zh();
        let worker=thread::Builder::new().name("harbor-tray".into()).spawn(move||unsafe{
            let instance=GetModuleHandleW(std::ptr::null());
            if instance.is_null(){let _=ready_tx.send(Err("GetModuleHandleW"));return;}
            let mut icons:[HICON;3]=[std::ptr::null_mut();3];
            for idx in 0..3 {
                icons[idx]=LoadImageW(instance,(102+idx) as *const u16,IMAGE_ICON,16,16,LR_DEFAULTCOLOR) as HICON;
                if icons[idx].is_null(){
                    for loaded in icons {if !loaded.is_null(){DestroyIcon(loaded);}}
                    let _=ready_tx.send(Err("LoadImageW"));return;
                }
            }
            let mut state=Box::new(State{tx,repaint,available:shared,icons,
                taskbar_created:RegisterWindowMessageW(wide("TaskbarCreated").as_ptr()),
                menu:MenuState{status:Status::Offline,can_start:false,can_stop:false,english}});
            let class=wide("AgentHarborConsoleTrayWindow");
            let mut wc:WNDCLASSW=std::mem::zeroed();
            wc.hInstance=instance; wc.lpfnWndProc=Some(wndproc); wc.lpszClassName=class.as_ptr();
            if RegisterClassW(&wc)==0{
                for icon in icons{DestroyIcon(icon);} let _=ready_tx.send(Err("RegisterClassW"));return;
            }
            let hwnd=CreateWindowExW(WS_EX_TOOLWINDOW,class.as_ptr(),class.as_ptr(),WS_POPUP,
                0,0,0,0,std::ptr::null_mut(),std::ptr::null_mut(),instance,(&mut *state as *mut State).cast());
            if hwnd.is_null(){
                UnregisterClassW(class.as_ptr(),instance);
                for icon in icons{DestroyIcon(icon);} let _=ready_tx.send(Err("CreateWindowExW"));return;
            }
            state.add(hwnd);
            if ready_tx.send(Ok(hwnd as isize)).is_err(){DestroyWindow(hwnd);}
            else{
                let mut msg:MSG=std::mem::zeroed();
                loop{let ret=GetMessageW(&mut msg,std::ptr::null_mut(),0,0);if ret<=0{break;}
                    TranslateMessage(&msg);DispatchMessageW(&msg);}
                if IsWindow(hwnd)!=0{DestroyWindow(hwnd);}
            }
            state.report_available(false);
            UnregisterClassW(class.as_ptr(),instance);
            for icon in icons{DestroyIcon(icon);}
        }).map_err(|e|e.to_string())?;
        let hwnd=match ready_rx.recv_timeout(Duration::from_secs(2)){
            Ok(Ok(hwnd))=>hwnd,Ok(Err(e))=>return Err(e.into()),Err(e)=>return Err(e.to_string()),
        };
        Ok(Self{hwnd,rx,available,last:None,worker:Some(worker)})
    }
    pub fn available(&self)->bool{self.available.load(Ordering::Acquire)}
    pub fn actions(&self)->Vec<Action>{self.rx.try_iter().take(32).collect()}
    pub fn update(&mut self,status:Status,can_start:bool,can_stop:bool){
        let next=MenuState{status,can_start,can_stop,english:!i18n::is_zh()};
        if self.last!=Some(next){
            if unsafe{PostMessageW(self.hwnd as HWND,UPDATE_MSG,next.bits(),0)}!=0{self.last=Some(next);}
            else{self.available.store(false,Ordering::Release);}
        }
    }
}
impl Drop for Tray{
    fn drop(&mut self){
        unsafe{PostMessageW(self.hwnd as HWND,WM_CLOSE,0,0);}
        if self.worker.as_ref().is_some_and(|t|t.is_finished()){
            if let Some(worker)=self.worker.take(){let _=worker.join();}
        }
    }
}
#[cfg(test)]
mod tests{
    use super::*;
    #[test]
    fn native_state_message_preserves_flags_and_status(){
        for status in [Status::Ready,Status::Busy,Status::Warning,Status::Offline]{
            for can_start in [false,true]{for can_stop in [false,true]{for english in [false,true]{
                let a=MenuState{status,can_start,can_stop,english};assert!(MenuState::from_bits(a.bits())==a);
            }}}
        }
    }
}
