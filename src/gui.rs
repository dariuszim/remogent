//! The window for people who have never seen a terminal. Windows only; one question per screen, native controls.
use crate::{host::{self, Event}, lang::t, sys, update};
use std::{cell::RefCell, ptr::{null, null_mut}, sync::mpsc as std_mpsc};
use tokio::{runtime::Runtime, sync::mpsc};
use windows_sys::Win32::{
    Foundation::*, Graphics::{Dwm::DwmSetWindowAttribute, Gdi::*},
    System::{Console::*, DataExchange::*, Diagnostics::Debug::MessageBeep, LibraryLoader::GetModuleHandleW, Memory::*, SystemInformation::GetLocalTime},
    UI::{Controls::*, HiDpi::GetDpiForSystem, Input::KeyboardAndMouse::*, WindowsAndMessaging::*},
};

const WIDTH: i32 = 560;
const MARGIN: i32 = 32;
const HEADER: i32 = 44;
const NEWS: u32 = WM_APP + 1;
const SS_OWNERDRAW: u32 = 0xd;
const SS_NOPREFIX: u32 = 0x80;

const INK: u32 = rgb(0x1f, 0x23, 0x28);
const GREY: u32 = rgb(0x59, 0x63, 0x6e);
const BLUE: u32 = rgb(0x1d, 0x3f, 0x9e);
const GREEN: u32 = rgb(0x1a, 0x6b, 0x35);
const RED: u32 = rgb(0xb3, 0x26, 0x1e);
const LIGHT: u32 = rgb(0xe9, 0xec, 0xf0);
const WHITE: u32 = rgb(0xff, 0xff, 0xff);

const fn rgb(r: u32, g: u32, b: u32) -> u32 {
    r | g << 8 | b << 16
}

#[derive(Clone, Copy, PartialEq)]
enum Do { Ask = 100, Admin, Care, CareOn, CareOff, Copy, Yes, No, Stop, Details, Home, Update, Quit }
const ALL: [Do; 13] = [Do::Ask, Do::Admin, Do::Care, Do::CareOn, Do::CareOff, Do::Copy, Do::Yes, Do::No, Do::Stop, Do::Details, Do::Home, Do::Update, Do::Quit];

enum Item<'a> {
    Title(&'a str),
    Text(&'a str, u32),
    Small(&'a str),
    Code(&'a str),
    Button(Do, &'a str, u32),
    Check(Do, &'a str, bool),
    /// Text that changes while the page is shown.
    Live(&'a str),
    Log(&'a str),
}
use Item::*;

#[derive(Clone, PartialEq)]
enum Page { Home, Care, Wait, Ask, Active, Busy(&'static str), End(&'static str, String, bool) }

enum News { Host(Event), Ended(Result<(), String>), Newer(String), Updated(Result<(), String>), CareOff(Result<(), String>) }

struct App {
    window: HWND,
    rt: Runtime,
    tx: std_mpsc::Sender<News>,
    rx: std_mpsc::Receiver<News>,
    keys: Option<mpsc::Sender<String>>,
    page: Page,
    pair: bool,
    asked: (u32, std::time::Instant),
    admin: bool,
    code: String,
    name: String,
    until: String,
    activity: String,
    log: String,
    details: bool,
    newer: Option<String>,
    controls: Vec<HWND>,
    live: HWND,
    logbox: HWND,
    fonts: [HFONT; 4], // title, text, small, code
}

thread_local!(static APP: RefCell<Option<App>> = const { RefCell::new(None) });

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

fn px(n: i32) -> i32 {
    n * unsafe { GetDpiForSystem() } as i32 / 96
}

/// True after a double click: nobody is looking at a terminal. Older Windows opens one anyway, so close it.
pub fn no_terminal() -> bool {
    unsafe {
        let n = GetConsoleProcessList([0; 2].as_mut_ptr(), 2);
        if n == 1 {
            FreeConsole();
            for h in [STD_INPUT_HANDLE, STD_OUTPUT_HANDLE, STD_ERROR_HANDLE] {
                SetStdHandle(h, null_mut()); // closed by now; printing must go nowhere
            }
        }
        n <= 1
    }
}

/// The manifest keeps Windows from opening a console for us. A command started without one, such as permanent access
/// after logon, needs it: its window is how the owner sees that access is on.
pub fn need_terminal() {
    unsafe {
        if GetConsoleProcessList([0; 2].as_mut_ptr(), 2) == 0 && GetStdHandle(STD_OUTPUT_HANDLE).is_null() {
            AllocConsole();
        }
    }
}

fn post(window: isize) {
    unsafe { PostMessageW(window as HWND, NEWS, 0, 0) };
}

/// `start`: "" for the first page, "share" or "pair" to go straight there, e.g. after getting administrator rights.
pub fn run(start: &str) {
    unsafe {
        let class = wide("Latchbell");
        let instance = GetModuleHandleW(null());
        RegisterClassW(&WNDCLASSW {
            lpfnWndProc: Some(on_message),
            hInstance: instance,
            hIcon: LoadIconW(instance, 1 as _),
            hCursor: LoadCursorW(null_mut(), IDC_ARROW),
            hbrBackground: GetStockObject(WHITE_BRUSH),
            lpszClassName: class.as_ptr(),
            ..std::mem::zeroed()
        });
        let window = CreateWindowExW(WS_EX_CONTROLPARENT, class.as_ptr(), wide("Latchbell").as_ptr(),
            WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX | WS_CLIPCHILDREN, CW_USEDEFAULT, CW_USEDEFAULT, px(WIDTH), px(400), null_mut(), null_mut(), instance, null());
        // Windows 11 joins the title bar with our header; older ones ignore this.
        for (what, color) in [(35 /* DWMWA_CAPTION_COLOR */, BLUE), (36 /* DWMWA_TEXT_COLOR */, WHITE)] {
            DwmSetWindowAttribute(window, what, &color as *const u32 as _, 4);
        }
        let font = |points: i32, weight: u32, face: &str| CreateFontW(-px(points * 96 / 72), 0, 0, 0, weight as i32, 0, 0, 0, DEFAULT_CHARSET as u32, 0, 0, CLEARTYPE_QUALITY as u32, 0, wide(face).as_ptr());
        let (tx, rx) = std_mpsc::channel();
        let handle = window as isize;
        let sink = tx.clone();
        let _ = host::UI.set(Box::new(move |e| {
            let _ = sink.send(News::Host(e));
            post(handle);
        }));
        let rt = Runtime::new().expect("tokio");
        let sink = tx.clone();
        rt.spawn(async move {
            if let Some(v) = update::available().await {
                let _ = sink.send(News::Newer(v));
                post(handle);
            }
        });
        let mut app = App {
            window, rt, tx, rx, keys: None, page: Page::Home, pair: false, asked: (0, std::time::Instant::now()), admin: false, code: String::new(), name: String::new(), until: String::new(),
            activity: String::new(), log: String::new(), details: false, newer: None, controls: vec![], live: null_mut(), logbox: null_mut(),
            fonts: [font(20, FW_SEMIBOLD, "Segoe UI"), font(12, FW_NORMAL, "Segoe UI"), font(10, FW_NORMAL, "Segoe UI"), font(30, FW_BOLD, "Consolas")],
        };
        match start {
            "share" => app.share(false),
            "pair" => app.share(true),
            "care-off" => app.care_off(),
            "update" => app.update(),
            _ => app.show(Page::Home),
        }
        APP.set(Some(app));
        // No focus frame until the keyboard is used.
        SendMessageW(window, WM_CHANGEUISTATE, (UIS_SET | UISF_HIDEFOCUS << 16) as usize, 0);
        ShowWindow(window, SW_SHOWNORMAL);
        SetForegroundWindow(window);
        let mut m = std::mem::zeroed();
        while GetMessageW(&mut m, null_mut(), 0, 0) > 0 {
            if IsDialogMessageW(window, &m) == 0 {
                TranslateMessage(&m);
                DispatchMessageW(&m);
            }
        }
        // Ends the session and kills commands still running.
        if let Some(app) = APP.take() {
            app.rt.shutdown_timeout(std::time::Duration::from_secs(5));
        }
    }
}

unsafe extern "system" fn on_message(window: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    // Calls made while a page is being built come back here; those need nothing from the app.
    let with = |f: &mut dyn FnMut(&mut App)| APP.with(|a| if let Ok(mut a) = a.try_borrow_mut() { a.as_mut().map(f); });
    unsafe {
        match msg {
            NEWS => with(&mut |a| while let Ok(n) = a.rx.try_recv() { a.news(n) }),
            WM_COMMAND => {
                let mut id = w & 0xffff;
                if id == IDOK as usize {
                    id = GetDlgCtrlID(GetFocus()) as usize; // Enter presses the focused button
                }
                if let Some(d) = ALL.into_iter().find(|d| *d as usize == id) {
                    with(&mut |a| a.click(d));
                }
            }
            WM_CLOSE => {
                let (mut active, mut busy) = (false, false);
                with(&mut |a| (active, busy) = (a.page == Page::Active, matches!(a.page, Page::Busy(_))));
                if busy {
                    MessageBeep(MB_ICONQUESTION); // half-done changes to permanent access would be worse than waiting
                } else if !active || MessageBoxW(window, wide(t("End the visit and close the program?", "Zakończyć pomoc i zamknąć program?")).as_ptr(), wide("Latchbell").as_ptr(), MB_YESNO | MB_ICONQUESTION) == IDYES {
                    DestroyWindow(window);
                }
            }
            WM_DESTROY => PostQuitMessage(0),
            WM_CTLCOLORSTATIC | WM_CTLCOLORBTN => {
                SetTextColor(w as HDC, GetWindowLongPtrW(l as HWND, GWLP_USERDATA) as u32);
                SetBkColor(w as HDC, WHITE);
                return GetStockObject(WHITE_BRUSH) as LRESULT;
            }
            WM_ERASEBKGND => {
                let mut r = std::mem::zeroed();
                GetClientRect(window, &mut r);
                FillRect(w as HDC, &r, GetStockObject(WHITE_BRUSH) as HBRUSH);
                r.bottom = px(HEADER);
                draw_header(w as HDC, r);
                return 1;
            }
            WM_DRAWITEM => {
                draw_button(&*(l as *const DRAWITEMSTRUCT));
                return 1;
            }
            _ => return DefWindowProcW(window, msg, w, l),
        }
        0
    }
}

unsafe fn draw_header(dc: HDC, mut r: RECT) {
    unsafe {
        let brush = CreateSolidBrush(BLUE);
        FillRect(dc, &r, brush);
        DeleteObject(brush as HGDIOBJ);
        let icon = LoadImageW(GetModuleHandleW(null()), 1 as _, IMAGE_ICON, px(28), px(28), 0);
        DrawIconEx(dc, px(MARGIN), px((HEADER - 28) / 2), icon as HICON, px(28), px(28), 0, null_mut(), DI_NORMAL);
        DestroyIcon(icon as HICON);
        let font = CreateFontW(-px(20), 0, 0, 0, FW_SEMIBOLD as i32, 0, 0, 0, DEFAULT_CHARSET as u32, 0, 0, CLEARTYPE_QUALITY as u32, 0, wide("Segoe UI").as_ptr());
        let old = SelectObject(dc, font as HGDIOBJ);
        SetBkMode(dc, TRANSPARENT as _);
        SetTextColor(dc, WHITE);
        r.left = px(MARGIN + 36);
        DrawTextW(dc, wide("Latchbell").as_ptr(), -1, &mut r, DT_VCENTER | DT_SINGLELINE);
        SelectObject(dc, old);
        DeleteObject(font as HGDIOBJ);
    }
}

/// Buttons, and the code: a house number plate.
unsafe fn draw_button(d: &DRAWITEMSTRUCT) {
    unsafe {
        let color = GetWindowLongPtrW(d.hwndItem, GWLP_USERDATA) as u32;
        let (mut r, dc) = (d.rcItem, d.hDC);
        let brush = CreateSolidBrush(color);
        FillRect(dc, &r, GetStockObject(WHITE_BRUSH) as HBRUSH);
        let old = (SelectObject(dc, brush as HGDIOBJ), SelectObject(dc, GetStockObject(NULL_PEN)));
        RoundRect(dc, r.left, r.top, r.right + 1, r.bottom + 1, px(10), px(10));
        if d.CtlType == ODT_STATIC {
            let pen = CreatePen(PS_SOLID, px(2), WHITE);
            SelectObject(dc, pen as HGDIOBJ);
            let i = px(5);
            RoundRect(dc, r.left + i, r.top + i, r.right - i, r.bottom - i, px(8), px(8));
            SelectObject(dc, old.1);
            DeleteObject(pen as HGDIOBJ);
        }
        SelectObject(dc, old.0);
        SelectObject(dc, old.1);
        DeleteObject(brush as HGDIOBJ);
        let mut text = [0u16; 200];
        let n = GetWindowTextW(d.hwndItem, text.as_mut_ptr(), 200);
        SelectObject(dc, SendMessageW(d.hwndItem, WM_GETFONT, 0, 0) as HGDIOBJ);
        SetBkMode(dc, TRANSPARENT as _);
        SetTextColor(dc, if color == LIGHT { INK } else { WHITE });
        if d.itemState & ODS_SELECTED != 0 {
            OffsetRect(&mut r, 0, px(1));
        }
        DrawTextW(dc, text.as_ptr(), n, &mut r, DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX);
        if d.itemState & ODS_FOCUS != 0 && d.itemState & ODS_NOFOCUSRECT == 0 {
            let mut f = d.rcItem;
            InflateRect(&mut f, -px(4), -px(4));
            SetTextColor(dc, INK);
            DrawFocusRect(dc, &f);
        }
    }
}

fn scam() -> &'static str {
    t("Careful: a bank, the police or Microsoft never ask for this. If a stranger is calling, hang up.",
        "Uwaga: bank, policja ani Microsoft nigdy nie proszą o taki dostęp. Jeśli dzwoni ktoś obcy, rozłącz się.")
}

impl App {
    fn show(&mut self, page: Page) {
        self.page = page.clone();
        let admin = sys::elevated();
        let care = sys::care_enabled();
        let update = self.newer.as_ref().map(|v| tr!("Update to version {v}", "Zaktualizuj program do wersji {v}"));
        let ask = tr!("“{}” asks for access to this computer.", "„{}” prosi o dostęp do tego komputera.", self.name);
        let who = tr!("“{}” is helping. You can watch and use the computer as usual.", "Pomaga: „{}”. Możesz patrzeć i normalnie korzystać z komputera.", self.name);
        let until = tr!("Access ends by itself at {}.", "Dostęp skończy się sam o {}.", self.until);
        let items = match &page {
            Page::Home => {
                let mut v = vec![Title(t("Get help with this computer", "Pomoc przy tym komputerze")),
                    Text(t("Someone you trust connects over the internet and, with their AI assistant, checks this computer and fixes it. You decide when it starts and when it ends.", "Osoba, której ufasz, połączy się z tym komputerem przez internet i ze swoim asystentem AI sprawdzi go i naprawi. Ty decydujesz, kiedy zacząć i kiedy skończyć."), INK),
                    Button(Do::Ask, t("Ask for help", "Poproś o pomoc"), BLUE)];
                if admin {
                    v.push(Small(t("Your helper will be able to change Windows settings.", "Osoba pomagająca będzie mogła zmieniać ustawienia Windowsa.")));
                } else {
                    v.push(Check(Do::Admin, t("Also allow changing Windows settings", "Pozwól też zmieniać ustawienia Windowsa"), self.admin));
                    v.push(Small(t("Tick this if your helper asks for it. Windows will then ask you to confirm: choose “Yes”.", "Zaznacz, jeśli prosi o to osoba, która pomaga. Windows zapyta Cię wtedy o zgodę: wybierz „Tak”.")));
                }
                if care {
                    v.push(Text(t("✓ Ongoing care is on: a trusted person can connect without asking.", "✓ Stała opieka jest włączona: zaufana osoba może łączyć się bez pytania."), GREEN));
                    v.push(Button(Do::CareOff, t("Turn off ongoing care", "Wyłącz stałą opiekę"), LIGHT));
                } else {
                    v.push(Button(Do::Care, t("Ongoing care…", "Stała opieka…"), LIGHT));
                }
                if let Some(u) = &update {
                    v.push(Button(Do::Update, u, LIGHT));
                }
                v
            }
            Page::Care => vec![Title(t("Ongoing care", "Stała opieka")),
                Text(t("A trusted person will be able to connect to this computer at any time, also after it restarts. You will not have to click anything or give a code.", "Zaufana osoba będzie mogła łączyć się z tym komputerem w każdej chwili, także po jego ponownym uruchomieniu. Nie musisz wtedy nic klikać ani podawać kodu."), INK),
                Text(t("They will have full access to the computer and your files, without asking you. Turn this on only for someone you trust completely, such as family.", "Będzie miała pełny dostęp do komputera i plików, bez pytania Cię o zgodę. Włącz to tylko dla kogoś, komu w pełni ufasz, na przykład z rodziny."), RED),
                Small(t("You can turn this off here at any time. Windows will ask you to confirm: choose “Yes”.", "Możesz to wyłączyć w tym programie w każdej chwili. Windows zapyta Cię o zgodę: wybierz „Tak”.")),
                Button(Do::CareOn, t("Turn on ongoing care", "Włącz stałą opiekę"), BLUE), Button(Do::Home, t("Back", "Wróć"), LIGHT)],
            Page::Wait if self.code.is_empty() => vec![Title(t("Connecting…", "Łączę z internetem…")), Text(t("This takes a few seconds.", "To potrwa kilka sekund."), INK), Button(Do::Stop, t("Cancel", "Anuluj"), LIGHT)],
            Page::Wait => vec![Title(t("Read out this code", "Podaj ten kod")),
                Text(t("Call the person helping you and read them the code. You can also copy it and send it in a message.", "Zadzwoń do osoby, która Ci pomaga, i podyktuj jej kod. Możesz go też skopiować i wysłać w wiadomości."), INK),
                Code(&self.code),
                Small(t("Capitals do not matter. There is no letter O, I or L in the code: those are zeros and ones.", "Wielkość liter nie ma znaczenia. W kodzie nie ma liter O, I ani L: to zera i jedynki.")),
                Button(Do::Copy, t("Copy the code", "Skopiuj kod"), BLUE), Live(t("Waiting for the connection. Keep this window open.", "Czekam na połączenie. Nie zamykaj tego okna.")), Text(scam(), RED), Button(Do::Stop, t("Cancel", "Anuluj"), LIGHT)],
            Page::Ask => vec![Title(t("Let them in?", "Czy zezwalasz na dostęp?")), Text(&ask, INK),
                Text(match (self.pair, admin) {
                    (true, _) => t("If you agree, they can connect at any time, also after a restart, and change anything without asking.", "Po zgodzie będzie mogła łączyć się zawsze, także po ponownym uruchomieniu komputera, i zmieniać wszystko bez pytania."),
                    (_, true) => t("If you agree, they can see your files and change Windows settings.", "Po zgodzie zobaczy Twoje pliki i będzie mogła zmieniać ustawienia Windowsa."),
                    _ => t("If you agree, they can see your files and run programs on your account.", "Po zgodzie zobaczy Twoje pliki i będzie mogła uruchamiać programy na Twoim koncie."),
                }, INK),
                Text(scam(), RED), Button(Do::Yes, t("Yes, I know them", "Tak, znam tę osobę"), BLUE), Button(Do::No, t("No", "Nie"), LIGHT)],
            Page::Active => {
                let mut v = vec![Title(t("Your helper is here", "Pomoc trwa")), Text(&who, GREEN), Live(&self.activity), Button(Do::Stop, t("End the visit", "Zakończ pomoc"), RED), Small(&until)];
                v.push(Button(Do::Details, if self.details { t("Hide details", "Ukryj szczegóły") } else { t("Show details", "Pokaż szczegóły") }, LIGHT));
                if self.details {
                    v.push(Log(&self.log));
                }
                v
            }
            Page::Busy(text) => vec![Title(text), Text(t("One moment, keep this window open.", "Poczekaj chwilę, nie zamykaj tego okna."), INK)],
            Page::End(title, text, home) => {
                let mut v = vec![Title(title), Text(text, INK), Button(Do::Quit, t("Close", "Zamknij program"), BLUE)];
                if *home {
                    v.push(Button(Do::Home, t("Back to the start", "Wróć na początek"), LIGHT));
                }
                v
            }
        };
        unsafe { build(self.window, &items, &self.fonts, &mut self.controls, &mut self.live, &mut self.logbox) }
        // Refusing must be as easy as agreeing, so Enter alone never lets anybody in.
        let first = match self.page { Page::Ask => Do::No, Page::Home => Do::Ask, Page::Wait => Do::Copy, Page::Active => Do::Details, Page::Care => Do::Home, _ => Do::Quit };
        unsafe { SetFocus(GetDlgItem(self.window, first as i32)) };
    }

    fn news(&mut self, n: News) {
        match n {
            News::Host(Event::Code { code, minutes }) => {
                self.code = code;
                self.until = clock(minutes);
                self.show(Page::Wait);
            }
            News::Host(Event::Ask { n, name }) => {
                self.asked = (n, std::time::Instant::now());
                self.name = name;
                self.show(Page::Ask);
                unsafe {
                    MessageBeep(MB_ICONQUESTION);
                    ShowWindow(self.window, SW_RESTORE);
                    SetForegroundWindow(self.window);
                    FlashWindow(self.window, 1);
                }
            }
            News::Host(Event::GaveUp) => {
                self.show(Page::Wait);
                self.live(t("They disconnected before you answered. The code still works, waiting for another try.", "Połączenie zostało przerwane, zanim padła odpowiedź. Kod nadal działa, czekam na kolejną próbę."));
            }
            News::Host(Event::Approved) => {
                self.activity = t("In a moment you will see here what is happening.", "Za chwilę zobaczysz tu, co się dzieje.").into();
                self.show(if self.pair { Page::Busy(t("Turning on ongoing care…", "Włączam stałą opiekę…")) } else { Page::Active });
            }
            News::Host(Event::Log(line)) => {
                if let Some(text) = plain(&line) {
                    self.activity = tr!("Last step ({}): {text}", "Ostatnia czynność ({}): {text}", clock(0));
                }
                let short = shorten(&line);
                self.log += &format!("{}  {}\r\n", clock(0), short.replace('\n', "\r\n"));
                if self.log.len() > 120_000 {
                    let cut = self.log.char_indices().map(|(i, _)| i).find(|i| *i >= self.log.len() - 60_000).unwrap_or(0);
                    self.log.drain(..cut);
                }
                if self.page == Page::Active {
                    let text = self.activity.clone();
                    self.live(&text);
                    if self.details {
                        unsafe {
                            SetWindowTextW(self.logbox, wide(&self.log).as_ptr());
                            SendMessageW(self.logbox, EM_LINESCROLL, 0, 100_000);
                        }
                    }
                }
            }
            News::Ended(r) => {
                let (refused, helped) = (self.page == Page::Ask, self.page == Page::Active);
                let on = self.pair && matches!(self.page, Page::Busy(_));
                self.keys = None;
                self.show(match r {
                    Err(e) => failed(e),
                    Ok(()) if on => Page::End(t("Ongoing care is on", "Stała opieka jest włączona"), tr!("“{}” can now help at any time. You can turn this off here.", "„{}” może teraz pomagać w każdej chwili. Wyłączysz to w tym programie.", self.name), true),
                    Ok(()) if helped => Page::End(t("The visit is over", "Pomoc zakończona"), t("The connection is closed. That code lets nobody in any more.", "Połączenie jest zamknięte. Nikt nie ma już dostępu przez ten kod.").into(), true),
                    Ok(()) if refused => Page::End(t("Nobody was let in", "Nie udzielono dostępu"), t("Nobody connected to this computer.", "Nikt nie połączył się z tym komputerem.").into(), true),
                    Ok(()) => Page::Home,
                });
            }
            News::Newer(v) => {
                self.newer = Some(v);
                if self.page == Page::Home {
                    self.show(Page::Home);
                }
            }
            News::Updated(Ok(())) => {
                // Same path, new file.
                let _ = std::env::current_exe().and_then(|exe| std::process::Command::new(exe).arg("gui").spawn());
                unsafe { DestroyWindow(self.window) };
            }
            News::CareOff(Ok(())) if sys::care_enabled() && !sys::elevated() => self.elevate("care-off"),
            News::CareOff(Ok(())) if sys::care_enabled() => self.show(failed(t("permanent access is still on", "stały dostęp nadal jest włączony").into())),
            News::CareOff(Ok(())) => self.show(Page::End(t("Ongoing care is off", "Stała opieka jest wyłączona"), t("Nobody can connect to this computer without your consent any more.", "Nikt nie może już łączyć się z tym komputerem bez Twojej zgody.").into(), true)),
            News::Updated(Err(e)) | News::CareOff(Err(e)) => self.show(failed(e)),
        }
    }

    fn live(&self, text: &str) {
        unsafe { SetWindowTextW(self.live, wide(text).as_ptr()) };
    }

    fn click(&mut self, d: Do) {
        match d {
            Do::Admin => self.admin = unsafe { SendMessageW(GetDlgItem(self.window, d as i32), BM_GETCHECK, 0, 0) } == BST_CHECKED as isize,
            Do::Ask if self.admin && !sys::elevated() => self.elevate("share"),
            Do::Ask => self.share(false),
            Do::Care => self.show(Page::Care),
            Do::CareOn if !sys::elevated() => self.elevate("pair"),
            Do::CareOn => self.share(true),
            Do::CareOff => self.care_off(),
            Do::Copy => {
                let done = unsafe { copy(self.window, &self.code) };
                self.live(if done { t("Code copied. Paste it in a message to your helper. Keep this window open.", "Kod skopiowany. Wklej go w wiadomości do osoby, która pomaga. Nie zamykaj tego okna.") } else { t("Could not copy. Read the code out over the phone.", "Nie udało się skopiować. Podyktuj kod przez telefon.") });
            }
            // A click meant for the page before this one must not let anybody in.
            Do::Yes if self.asked.1.elapsed().as_millis() < 1000 => {}
            Do::Yes => self.key(&format!("yes {}", self.asked.0)),
            Do::No => {
                self.key("no");
                if let Some(keys) = self.keys.clone() {
                    // After a refusal the code is of no use, but let the other side hear the answer first.
                    self.rt.spawn(async move {
                        tokio::time::sleep(std::time::Duration::from_secs(1)).await;
                        let _ = keys.send("q".into()).await;
                    });
                }
            }
            Do::Stop => self.key("q"),
            Do::Details => {
                self.details = !self.details;
                self.show(Page::Active);
            }
            Do::Home => self.show(Page::Home),
            // The copy that runs as SYSTEM must not be left behind.
            Do::Update if sys::admin_care() && !sys::elevated() => self.elevate("update"),
            Do::Update => self.update(),
            Do::Quit => unsafe { DestroyWindow(self.window); },
        }
    }

    fn key(&self, k: &str) {
        if let Some(keys) = &self.keys {
            let _ = keys.try_send(k.into());
        }
    }

    fn spawn(&self, job: impl Future<Output = anyhow::Result<()>> + Send + 'static, news: fn(Result<(), String>) -> News) {
        let (tx, window) = (self.tx.clone(), self.window as isize);
        self.rt.spawn(async move {
            // A task of its own, so that even a panic gets reported instead of leaving the page stuck.
            let r = tokio::spawn(job).await.unwrap_or_else(|e| Err(e.into())).map_err(|e| format!("{e:#}"));
            let _ = tx.send(news(r));
            post(window);
        });
    }

    fn share(&mut self, pair: bool) {
        let (tx, rx) = mpsc::channel(8);
        self.keys = Some(tx);
        self.pair = pair;
        self.details = false;
        self.code.clear();
        self.log.clear();
        self.spawn(host::share(if pair { 15 } else { 60 }, pair, rx), News::Ended);
        self.show(Page::Wait);
    }

    fn update(&mut self) {
        self.show(Page::Busy(t("Updating…", "Aktualizuję program…")));
        self.spawn(async { update::update().await }, News::Updated);
    }

    fn care_off(&mut self) {
        self.show(Page::Busy(t("Turning off ongoing care…", "Wyłączam stałą opiekę…")));
        self.spawn(async { tokio::task::spawn_blocking(sys::care_off).await? }, News::CareOff);
    }

    fn elevate(&mut self, then: &str) {
        match sys::relaunch_elevated(&format!("gui {then}")) {
            Ok(()) => unsafe { DestroyWindow(self.window); },
            Err(_) => self.show(Page::End(t("Windows was not given permission", "Windows nie dostał zgody"), t("Without it, settings cannot be changed. Try again and choose “Yes”, or ask for help without that option.", "Bez niej nie można zmieniać ustawień komputera. Możesz spróbować jeszcze raz i wybrać „Tak” albo poprosić o pomoc bez tej opcji.").into(), true)),
        }
    }
}

/// The owner must be able to see what is run, so anything left out is announced, and never the end: helper code comes first.
fn shorten(line: &str) -> String {
    const PART: usize = 6000;
    let n = line.chars().count();
    if n <= 2 * PART {
        return line.into();
    }
    let (head, tail): (String, String) = (line.chars().take(PART).collect(), line.chars().skip(n - PART).collect());
    format!("{head}\n{}\n{tail}", tr!("[... {} characters not shown ...]", "[... pominięto znaków: {} ...]", n - 2 * PART))
}

fn failed(e: String) -> Page {
    Page::End(t("Something went wrong", "Coś się nie udało"), tr!("Check that the internet works and try again.\n\nDetails for your helper: {e}", "Sprawdź, czy działa internet, i spróbuj jeszcze raz.\n\nSzczegóły dla osoby pomagającej: {e}"), true)
}

/// What the helper is doing, in words. Agents start a script with a `# comment` meant for the owner.
fn plain(line: &str) -> Option<String> {
    let line = line.trim_start();
    if let Some(command) = line.strip_prefix('$') {
        let comment = command.trim_start().lines().next()?.strip_prefix('#').map(|c| c.trim_start_matches('#').trim().chars().take(120).collect::<String>());
        return Some(match comment.as_deref() {
            // The first two are in the scripts that come with the skill.
            None | Some("" | "Checking this computer") => t("checking this computer", "sprawdzanie komputera").into(),
            Some("Working in a program window") => t("working in a program window", "praca w oknie programu").into(),
            Some(c) => c.into(),
        });
    }
    match line.chars().next()? {
        '↓' => Some(t("saving a file on this computer", "zapisywanie pliku na tym komputerze").into()),
        '↑' => Some(t("copying a file to your helper", "kopiowanie pliku do osoby pomagającej").into()),
        _ => None,
    }
}

fn clock(after_minutes: u64) -> String {
    let mut t = unsafe { std::mem::zeroed() };
    unsafe { GetLocalTime(&mut t) };
    let m = (t.wHour as u64 * 60 + t.wMinute as u64 + after_minutes) % (24 * 60);
    format!("{}:{:02}", m / 60, m % 60)
}

unsafe fn copy(window: HWND, text: &str) -> bool {
    let text = wide(text);
    unsafe {
        if OpenClipboard(window) == 0 {
            return false;
        }
        EmptyClipboard();
        let memory = GlobalAlloc(GMEM_MOVEABLE, text.len() * 2);
        let p = GlobalLock(memory) as *mut u16;
        let ok = !p.is_null() && {
            p.copy_from_nonoverlapping(text.as_ptr(), text.len());
            GlobalUnlock(memory);
            !SetClipboardData(13 /* CF_UNICODETEXT */, memory).is_null()
        };
        CloseClipboard();
        ok
    }
}

/// Replaces the page: stacks the items and makes the window exactly as tall as they need.
unsafe fn build(window: HWND, items: &[Item], fonts: &[HFONT; 4], controls: &mut Vec<HWND>, live: &mut HWND, logbox: &mut HWND) {
    unsafe {
        if IsIconic(window) != 0 {
            ShowWindow(window, SW_SHOWNOACTIVATE); // the size of a minimised window cannot be changed
        }
        SendMessageW(window, WM_SETREDRAW, 0, 0);
        let first = controls.is_empty();
        for c in controls.drain(..) {
            DestroyWindow(c);
        }
        let (width, mut y) = (px(WIDTH - 2 * MARGIN), px(HEADER + 14));
        let dc = GetDC(window);
        for item in items {
            let (text, font, color, id) = match *item {
                Title(t) => (t, fonts[0], INK, 0),
                Text(t, c) => (t, fonts[1], c, 0),
                Live(t) => (t, fonts[1], INK, 0),
                Small(t) => (t, fonts[2], GREY, 0),
                Code(t) => (t, fonts[3], BLUE, 0),
                Log(t) => (t, fonts[2], INK, 0),
                Button(d, t, c) => (t, fonts[1], c, d as i32),
                Check(d, t, _) => (t, fonts[1], INK, d as i32),
            };
            let text = wide(text);
            let mut r = RECT { left: 0, top: 0, right: width, bottom: 0 };
            SelectObject(dc, font as HGDIOBJ);
            DrawTextW(dc, text.as_ptr(), -1, &mut r, DT_CALCRECT | DT_WORDBREAK | DT_NOPREFIX);
            let line = line_height(dc);
            let (class, style, height, gap) = match item {
                Button(..) => ("BUTTON", BS_OWNERDRAW as u32 | WS_TABSTOP, px(42), 12),
                Check(..) => ("BUTTON", BS_AUTOCHECKBOX as u32 | WS_TABSTOP, r.bottom + px(6), 4),
                Log(_) => ("EDIT", (ES_MULTILINE | ES_READONLY | ES_AUTOVSCROLL) as u32 | WS_VSCROLL | WS_BORDER | WS_TABSTOP, px(120), 12),
                Live(_) => ("STATIC", SS_NOPREFIX, line * 3, 8), // room for longer text later
                Code(_) => ("STATIC", SS_OWNERDRAW, px(70), 12),
                _ => ("STATIC", SS_NOPREFIX, r.bottom, 14),
            };
            let c = CreateWindowExW(0, wide(class).as_ptr(), text.as_ptr(), WS_CHILD | WS_VISIBLE | style, px(MARGIN), y, width, height,
                window, id as usize as HMENU, GetModuleHandleW(null()), null());
            SetWindowLongPtrW(c, GWLP_USERDATA, color as isize);
            SendMessageW(c, WM_SETFONT, font as usize, 0);
            match item {
                Check(_, _, true) => { SendMessageW(c, BM_SETCHECK, BST_CHECKED as usize, 0); }
                Live(_) => *live = c,
                Log(_) => {
                    *logbox = c;
                    SendMessageW(c, EM_LINESCROLL, 0, 100_000);
                }
                _ => {}
            }
            controls.push(c);
            y += height + px(gap);
        }
        ReleaseDC(window, dc);
        let mut r = RECT { left: 0, top: 0, right: px(WIDTH), bottom: y + px(12) };
        AdjustWindowRectEx(&mut r, GetWindowLongPtrW(window, GWL_STYLE) as u32, 0, WS_EX_CONTROLPARENT);
        let (w, h) = (r.right - r.left, r.bottom - r.top);
        // Start in the middle; later stay where the owner put it, unless the bottom would leave the screen.
        let (mut now, mut screen) = (r, r);
        GetWindowRect(window, &mut now);
        SystemParametersInfoW(SPI_GETWORKAREA, 0, &mut screen as *mut RECT as *mut _, 0);
        let (x, y) = if first { ((screen.left + screen.right - w) / 2, (screen.top + screen.bottom - h) / 3) } else { (now.left, now.top.min(screen.bottom - h)) };
        SetWindowPos(window, null_mut(), x, y.max(screen.top), w, h, SWP_NOZORDER | SWP_NOACTIVATE);
        SendMessageW(window, WM_SETREDRAW, 1, 0);
        RedrawWindow(window, null(), null_mut(), RDW_ERASE | RDW_FRAME | RDW_INVALIDATE | RDW_ALLCHILDREN);
    }
}

unsafe fn line_height(dc: HDC) -> i32 {
    unsafe {
        let mut m = std::mem::zeroed();
        GetTextMetricsW(dc, &mut m);
        m.tmHeight
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn nothing_is_hidden_silently() {
        let s = super::shorten(&format!("{}PAYLOAD", "ż#".repeat(9000)));
        assert!(s.ends_with("PAYLOAD") && s.contains("6007") && s.len() < 60_000);
        assert_eq!(super::shorten("$ id"), "$ id");
    }

    #[test]
    fn owner_sees_words_not_commands() {
        assert_eq!(super::plain("$ # Checking the disk\nGet-Volume").as_deref(), Some("Checking the disk"));
        assert_eq!(super::plain("$ Get-Volume").as_deref(), Some(super::t("checking this computer", "sprawdzanie komputera")));
        assert_eq!(super::plain("Agent connected: x"), None);
    }
}
