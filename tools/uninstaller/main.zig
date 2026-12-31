//! yard-uninstaller.exe — uninstall Yard.
//!
//! Shipped inside the app as `nsh\assets\helper\yard-uninstaller.exe` (declared in
//! `nsh.json` `windows.assets`) so NSH's own updater keeps it across updates. The
//! installer registers it as the Windows uninstall entry (`--uninstall`); it
//! relocates itself to %TEMP% first so the install root is not locked while it is
//! removed, cleans up NSH's notification/login-item registration by running
//! `Yard.exe --nsh-unregister`, then deletes the program files, shortcuts and
//! registry entry. User data (`%APPDATA%\neo-yard`) is kept unless `--purge`.
//!
//! GUI subsystem Win32 progress window; supports `--quiet`.

const std = @import("std");
const tool_common = @import("tool_common");
const win = tool_common.win32;
const fsops = tool_common.fsops;
const ui = tool_common.ui_kit;

const APP_NAME = "Yard";
const APP_EXE = "Yard.exe";
const APP_ID = "com.skyland.neoyard.app";
const UNINSTALLER_PREFIX = "neo-yard-uninstaller-";

const Options = struct {
    root: []const u8 = "",
    quiet: bool = false,
    purge: bool = false,
    from_temp: bool = false,
};

const Globals = struct {
    var io: std.Io = undefined;
    var alloc: std.mem.Allocator = undefined;
    var opts: Options = .{};
    var hwnd: ?win.HWND = null;
    var hwnd_atomic: std.atomic.Value(usize) = .init(0);
    var status_mu: std.Io.Mutex = .init;
    var status_buf: [512]u8 = undefined;
    var status_len: usize = 0;
    var percent: std.atomic.Value(u32) = .init(0);
    var done: std.atomic.Value(bool) = .init(false);
    var failed = false;
    var fail_msg: []const u8 = "";
    var dpi: u32 = 96;
    var app_icon: ?win.HICON = null;
    var hinst: ?win.HINSTANCE = null;
};

fn setStatus(io: std.Io, text: []const u8, pct: u32) void {
    Globals.status_mu.lockUncancelable(io);
    const n = @min(text.len, Globals.status_buf.len);
    @memcpy(Globals.status_buf[0..n], text[0..n]);
    Globals.status_len = n;
    Globals.status_mu.unlock(io);
    Globals.percent.store(pct, .release);
    if (Globals.hwnd) |h| {
        _ = win.PostMessageW(h, win.WM_APP + 1, @intCast(pct), 0);
    }
}

fn logLine(msg: []const u8) void {
    const base = win.getFolderPath(Globals.alloc, win.CSIDL_LOCAL_APPDATA) catch return;
    defer Globals.alloc.free(base);
    const path = std.fs.path.join(Globals.alloc, &.{ base, "Yard-uninstall.log" }) catch return;
    defer Globals.alloc.free(path);
    fsops.appendLog(Globals.alloc, Globals.io, path, msg);
}

fn fail(io: std.Io, alloc: std.mem.Allocator, comptime fmt: []const u8, args: anytype) void {
    _ = io;
    const msg = std.fmt.allocPrint(alloc, fmt, args) catch "uninstall failed";
    Globals.failed = true;
    Globals.fail_msg = msg;
    Globals.done.store(true, .release);
    logLine(msg);
    if (Globals.hwnd) |h| _ = win.PostMessageW(h, win.WM_APP + 2, 0, 0);
}

fn finishOk(io: std.Io, alloc: std.mem.Allocator) void {
    _ = io;
    _ = alloc;
    Globals.failed = false;
    Globals.fail_msg = "";
    Globals.done.store(true, .release);
    if (Globals.hwnd) |h| _ = win.PostMessageW(h, win.WM_APP + 2, 1, 0);
}

/// Quotes one argument using Windows `CommandLineToArgvW` backslash escaping rules.
fn appendWindowsArg(alloc: std.mem.Allocator, out: *std.ArrayList(u8), arg: []const u8) !void {
    try out.append(alloc, '"');
    var backslashes: usize = 0;
    for (arg) |ch| {
        if (ch == '\\') {
            backslashes += 1;
        } else if (ch == '"') {
            try out.appendNTimes(alloc, '\\', backslashes * 2 + 1);
            try out.append(alloc, '"');
            backslashes = 0;
        } else {
            if (backslashes > 0) try out.appendNTimes(alloc, '\\', backslashes);
            try out.append(alloc, ch);
            backslashes = 0;
        }
    }
    if (backslashes > 0) try out.appendNTimes(alloc, '\\', backslashes * 2);
    try out.append(alloc, '"');
}

fn buildRelaunchArgs(alloc: std.mem.Allocator, args: []const []const u8) ![]u8 {
    var out: std.ArrayList(u8) = .empty;
    errdefer out.deinit(alloc);
    var i: usize = 1;
    while (i < args.len) : (i += 1) {
        if (i > 1) try out.append(alloc, ' ');
        try appendWindowsArg(alloc, &out, args[i]);
    }
    return out.toOwnedSlice(alloc);
}

fn cleanupOldTempUninstallers(io: std.Io, alloc: std.mem.Allocator) void {
    var tbuf: [512]u16 = undefined;
    const n = win.GetTempPathW(tbuf.len, &tbuf);
    if (n == 0 or n > tbuf.len) return;
    const temp = std.unicode.utf16LeToUtf8Alloc(alloc, tbuf[0..n]) catch return;
    defer alloc.free(temp);
    const self_name = std.fmt.allocPrint(alloc, "{s}{d}.exe", .{ UNINSTALLER_PREFIX, win.GetCurrentProcessId() }) catch return;
    defer alloc.free(self_name);
    var dir = std.Io.Dir.cwd().openDir(io, temp, .{ .iterate = true }) catch return;
    defer dir.close(io);
    var it = dir.iterate();
    while (it.next(io) catch null) |entry| {
        if (!std.mem.startsWith(u8, entry.name, UNINSTALLER_PREFIX)) continue;
        if (!std.mem.endsWith(u8, entry.name, ".exe")) continue;
        if (std.ascii.eqlIgnoreCase(entry.name, self_name)) continue;
        dir.deleteFile(io, entry.name) catch {};
    }
}

/// Copies this exe into %TEMP% and relaunches it with the same arguments so that the
/// original file (inside <root>\nsh\assets\helper) is not locked while uninstalling.
/// Returns `true` if the temp copy was successfully spawned (caller should exit),
/// `false` if relocation failed and the caller should continue in place.
fn relocateToTemp(io: std.Io, alloc: std.mem.Allocator, args: []const []const u8) !bool {
    const self_path = try win.selfExePath(alloc);
    defer alloc.free(self_path);
    var tbuf: [512]u16 = undefined;
    const n = win.GetTempPathW(tbuf.len, &tbuf);
    if (n == 0 or n > tbuf.len) return error.NoTempDir;
    const temp = try std.unicode.utf16LeToUtf8Alloc(alloc, tbuf[0..n]);
    defer alloc.free(temp);
    const pid = win.GetCurrentProcessId();
    const temp_exe = try std.fmt.allocPrint(alloc, "{s}{s}{d}.exe", .{ temp, UNINSTALLER_PREFIX, pid });
    defer alloc.free(temp_exe);
    std.Io.Dir.cwd().createDirPath(io, temp) catch {};
    try fsops.copyFileStream(io, self_path, temp_exe);
    const flags = try buildRelaunchArgs(alloc, args);
    defer alloc.free(flags);
    const full_args = if (flags.len > 0)
        try std.fmt.allocPrint(alloc, "{s} --from-temp", .{flags})
    else
        try alloc.dupe(u8, "--from-temp");
    defer alloc.free(full_args);
    logLine("relocated uninstaller to temp");
    if (!win.shellExecute(alloc, temp_exe, full_args, null)) {
        std.Io.Dir.cwd().deleteFile(io, temp_exe) catch {};
        logLine("relocate spawn failed; continuing in place");
        return false;
    }
    return true;
}

/// Finds the install root from this executable's location (the uninstaller lives at
/// `<root>\nsh\assets\helper\yard-uninstaller.exe`): walks up until a directory holds
/// `nsh\app.json`.
fn rootFromSelf(alloc: std.mem.Allocator) ?[]u8 {
    const self_path = win.selfExePath(alloc) catch return null;
    defer alloc.free(self_path);
    var dir: []const u8 = std.fs.path.dirname(self_path) orelse return null;
    var depth: usize = 0;
    while (depth < 6) : (depth += 1) {
        const marker = std.fs.path.join(alloc, &.{ dir, "nsh", "app.json" }) catch return null;
        defer alloc.free(marker);
        if (fsops.exists(Globals.io, marker)) return alloc.dupe(u8, dir) catch null;
        dir = std.fs.path.dirname(dir) orelse break;
    }
    return null;
}

fn removeShortcuts(alloc: std.mem.Allocator, io: std.Io) void {
    const programs = win.getFolderPath(alloc, win.CSIDL_PROGRAMS) catch null;
    defer if (programs) |p| alloc.free(p);
    const desktop = win.getFolderPath(alloc, win.CSIDL_DESKTOPDIRECTORY) catch null;
    defer if (desktop) |p| alloc.free(p);
    const lnk_name = "Yard.lnk";
    if (programs) |base| {
        const p = std.fs.path.join(alloc, &.{ base, lnk_name }) catch null;
        defer if (p) |x| alloc.free(x);
        if (p) |x| fsops.removePath(io, x);
    }
    if (desktop) |base| {
        const p = std.fs.path.join(alloc, &.{ base, lnk_name }) catch null;
        defer if (p) |x| alloc.free(x);
        if (p) |x| fsops.removePath(io, x);
    }
}

/// Removes NSH's per-user registrations (notifications via `--nsh-unregister`, login
/// item under the app id) while the executable still exists.
fn unregisterNsh(alloc: std.mem.Allocator, root: []const u8) void {
    const exe = std.fs.path.join(alloc, &.{ root, APP_EXE }) catch return;
    defer alloc.free(exe);
    if (fsops.exists(Globals.io, exe)) {
        if (win.shellExecute(alloc, exe, "--nsh-unregister", root)) {
            _ = win.waitProcessesGone(alloc, root, 4000);
        }
    }
    win.removeLoginItem(alloc, APP_ID);
}

/// Removes NSH updater staging directories that sit next to the install root
/// (`.nsh-updater-staged-<pid>.<seq>-<app dir name>`), best effort.
fn cleanupSiblingStaging(io: std.Io, alloc: std.mem.Allocator, root: []const u8) void {
    const parent = std.fs.path.dirname(root) orelse return;
    const base = std.fs.path.basename(root);
    const suffix = std.fmt.allocPrint(alloc, "-{s}", .{base}) catch return;
    defer alloc.free(suffix);
    var dir = std.Io.Dir.cwd().openDir(io, parent, .{ .iterate = true }) catch return;
    defer dir.close(io);
    var it = dir.iterate();
    var names: [32][]u8 = undefined;
    _ = &names;
    while (it.next(io) catch null) |entry| {
        if (!std.mem.startsWith(u8, entry.name, ".nsh-updater-")) continue;
        if (!std.mem.endsWith(u8, entry.name, suffix)) continue;
        const p = std.fs.path.join(alloc, &.{ parent, entry.name }) catch continue;
        defer alloc.free(p);
        fsops.removePath(io, p);
    }
}

fn uninstall(io: std.Io, alloc: std.mem.Allocator, root: []const u8, purge: bool) void {
    setStatus(io, "正在准备卸载…", 5);
    if (!win.waitProcessesGone(alloc, root, 5000)) {
        setStatus(io, "正在结束占用中的进程…", 10);
        win.terminateProcessesUnderRoot(alloc, root);
    }
    // Program files/dirs: verify root can be opened before removing shortcuts/uninstall key.
    var dir = std.Io.Dir.cwd().openDir(io, root, .{ .iterate = true }) catch |err| {
        fail(io, alloc, "无法打开安装目录: {s}", .{@errorName(err)});
        return;
    };
    setStatus(io, "正在清理系统注册…", 25);
    unregisterNsh(alloc, root);
    removeShortcuts(alloc, io);
    win.unregisterUninstall(alloc);

    setStatus(io, "正在删除程序文件…", 55);
    var names: std.ArrayList([]u8) = .empty;
    defer {
        for (names.items) |n| alloc.free(n);
        names.deinit(alloc);
    }
    {
        defer dir.close(io);
        var it = dir.iterate();
        while (it.next(io) catch null) |entry| {
            const del = if (purge) true else blk: {
                if (fsops.isUpdaterLeftover(entry.name)) break :blk true;
                break :blk switch (fsops.classifyEntry(io, dir, entry.name)) {
                    .dir => fsops.isProgramDir(entry.name),
                    .file => fsops.isProgramRootFile(entry.name),
                    .other => false,
                };
            };
            if (del) names.append(alloc, alloc.dupe(u8, entry.name) catch continue) catch {};
        }
    }
    const total = names.items.len;
    for (names.items, 0..) |name, idx| {
        const p = std.fs.path.join(alloc, &.{ root, name }) catch continue;
        defer alloc.free(p);
        fsops.removePath(io, p);
        const pct: u32 = 55 + @as(u32, @intCast((@as(u64, idx + 1) * 35) / @max(total, 1)));
        setStatus(io, "正在删除程序文件…", pct);
    }
    cleanupSiblingStaging(io, alloc, root);
    if (purge) {
        setStatus(io, "正在删除残留文件…", 96);
        std.Io.Dir.cwd().deleteTree(io, root) catch {};
    } else {
        // Remove the install root too when nothing else lives there; user files
        // the installer did not ship stay, and so does the directory.
        std.Io.Dir.cwd().deleteDir(io, root) catch {};
    }
    logLine("uninstall: success");
    finishOk(io, alloc);
}

// ---------------------------------------------------------------- Win32 progress UI

const UPD_W: i32 = 440;
const UPD_H: i32 = 160;
const UPD_PAD: i32 = 22;
const UPD_ICON: i32 = 40;
const upd_style: u32 = win.WS_OVERLAPPED | win.WS_CAPTION | win.WS_SYSMENU | win.WS_CLIPCHILDREN;
const upd_ex_style: u32 = 0;

const wnd_class_name = std.unicode.utf8ToUtf16LeStringLiteral("NeoYardUninstallerWindow");

fn paintUninstaller(hdc: ?win.HDC, rc: win.RECT) void {
    const dpi = Globals.dpi;
    const alloc = Globals.alloc;
    const bg_brush = win.CreateSolidBrush(ui.col_bg) orelse return;
    defer _ = win.DeleteObject(bg_brush);
    _ = win.FillRect(hdc, &rc, bg_brush);

    const icon_sz = ui.px(UPD_ICON, dpi);
    if (Globals.app_icon) |ic| {
        _ = win.DrawIconEx(hdc, ui.px(UPD_PAD, dpi), ui.px(20, dpi), ic, icon_sz, icon_sz, 0, null, win.DI_NORMAL);
    }

    const f_title = ui.makeFont(17, dpi, win.FW_SEMIBOLD);
    defer if (f_title) |f| {
        _ = win.DeleteObject(f);
    };
    const f_sub = ui.makeFont(12, dpi, win.FW_NORMAL);
    defer if (f_sub) |f| {
        _ = win.DeleteObject(f);
    };
    const f_label = ui.makeFont(12, dpi, win.FW_MEDIUM);
    defer if (f_label) |f| {
        _ = win.DeleteObject(f);
    };

    const tx = ui.px(UPD_PAD + UPD_ICON + 12, dpi);
    ui.drawText(hdc, std.unicode.utf8ToUtf16LeStringLiteral("正在卸载 Yard"), .{ .left = tx, .top = ui.px(19, dpi), .right = ui.px(UPD_W - UPD_PAD, dpi), .bottom = ui.px(43, dpi) }, f_title, ui.col_fg, win.DT_LEFT | win.DT_VCENTER | win.DT_SINGLELINE);
    ui.drawText(hdc, std.unicode.utf8ToUtf16LeStringLiteral("正在清理程序文件，用户数据默认保留。"), .{ .left = tx, .top = ui.px(43, dpi), .right = ui.px(UPD_W - UPD_PAD, dpi), .bottom = ui.px(62, dpi) }, f_sub, ui.col_muted, win.DT_LEFT | win.DT_VCENTER | win.DT_SINGLELINE | win.DT_END_ELLIPSIS);

    ui.drawRoundedCard(hdc, ui.pxf(@floatFromInt(UPD_PAD), dpi), ui.pxf(76.0, dpi), ui.pxf(@floatFromInt(UPD_W - UPD_PAD * 2), dpi), ui.pxf(62.0, dpi), dpi);

    var pbuf: [512]u8 = undefined;
    Globals.status_mu.lockUncancelable(Globals.io);
    const plen = Globals.status_len;
    @memcpy(pbuf[0..plen], Globals.status_buf[0..plen]);
    Globals.status_mu.unlock(Globals.io);
    const status_slice: []const u8 = if (plen > 0) pbuf[0..plen] else "准备中…";
    const pct = Globals.percent.load(.acquire);

    ui.drawUtf8(alloc, hdc, status_slice, .{ .left = ui.px(UPD_PAD + 14, dpi), .top = ui.px(88, dpi), .right = ui.px(UPD_W - UPD_PAD - 56, dpi), .bottom = ui.px(108, dpi) }, f_sub, ui.col_muted, win.DT_LEFT | win.DT_VCENTER | win.DT_SINGLELINE | win.DT_END_ELLIPSIS);
    var pct_buf: [16]u8 = undefined;
    const pct_str = std.fmt.bufPrint(&pct_buf, "{d}%", .{@min(pct, 100)}) catch "0%";
    ui.drawUtf8(alloc, hdc, pct_str, .{ .left = ui.px(UPD_W - UPD_PAD - 54, dpi), .top = ui.px(88, dpi), .right = ui.px(UPD_W - UPD_PAD - 14, dpi), .bottom = ui.px(108, dpi) }, f_label, ui.col_subtle, win.DT_RIGHT | win.DT_VCENTER | win.DT_SINGLELINE);

    const fill = if (Globals.failed) ui.argb_err else if (Globals.done.load(.acquire)) ui.argb_ok else ui.argb_primary;
    ui.drawProgressBar(hdc, ui.pxf(@floatFromInt(UPD_PAD + 14), dpi), ui.pxf(115.0, dpi), ui.pxf(@floatFromInt(UPD_W - UPD_PAD * 2 - 28), dpi), ui.pxf(6.0, dpi), pct, fill);
}

fn wndProc(hwnd: ?win.HWND, msg: u32, wp: win.WPARAM, lp: win.LPARAM) callconv(.winapi) win.LRESULT {
    switch (msg) {
        win.WM_APP + 1 => {
            _ = win.InvalidateRect(hwnd, null, 0);
            return 0;
        },
        win.WM_APP + 2 => {
            _ = win.InvalidateRect(hwnd, null, 0);
            if (Globals.failed) {
                win.messageBox(Globals.alloc, hwnd, win.MB_OK | win.MB_ICONERROR, "卸载失败", Globals.fail_msg);
            }
            _ = win.DestroyWindow(hwnd);
            return 0;
        },
        win.WM_DPICHANGED => {
            Globals.dpi = @intCast(wp & 0xffff);
            if (Globals.app_icon) |old| _ = win.DestroyIcon(old);
            Globals.app_icon = ui.loadAppIcon(Globals.hinst, ui.px(UPD_ICON, Globals.dpi));
            ui.setWindowIcons(hwnd, Globals.hinst, Globals.dpi);
            const suggested: *const win.RECT = @ptrFromInt(@as(usize, @bitCast(lp)));
            _ = win.SetWindowPos(hwnd, null, suggested.left, suggested.top, suggested.right - suggested.left, suggested.bottom - suggested.top, win.SWP_NOZORDER | win.SWP_NOACTIVATE);
            _ = win.InvalidateRect(hwnd, null, 0);
            return 0;
        },
        win.WM_ERASEBKGND => return 1,
        win.WM_PAINT => {
            var ps: win.PAINTSTRUCT = undefined;
            const hdc = win.BeginPaint(hwnd, &ps) orelse return 0;
            defer _ = win.EndPaint(hwnd, &ps);
            var rc: win.RECT = undefined;
            _ = win.GetClientRect(hwnd, &rc);
            const bw = rc.right - rc.left;
            const bh = rc.bottom - rc.top;
            if (bw <= 0 or bh <= 0) return 0;
            const mem = win.CreateCompatibleDC(hdc) orelse {
                paintUninstaller(hdc, rc);
                return 0;
            };
            defer _ = win.DeleteDC(mem);
            const bmp = win.CreateCompatibleBitmap(hdc, bw, bh) orelse return 0;
            defer _ = win.DeleteObject(bmp);
            const old_bmp = win.SelectObject(mem, bmp);
            defer _ = win.SelectObject(mem, old_bmp);
            paintUninstaller(mem, rc);
            _ = win.BitBlt(hdc, 0, 0, bw, bh, mem, 0, 0, win.SRCCOPY);
            return 0;
        },
        win.WM_CLOSE => {
            // Ignore close while the uninstall is in progress.
            return 0;
        },
        win.WM_DESTROY => {
            win.PostQuitMessage(0);
            return 0;
        },
        else => return win.DefWindowProcW(hwnd, msg, wp, lp),
    }
}

fn runWorkerThread() void {
    const io = Globals.io;
    const alloc = Globals.alloc;
    uninstall(io, alloc, Globals.opts.root, Globals.opts.purge);
}

fn runProgressWindow(io: std.Io, alloc: std.mem.Allocator) void {
    const hinst = win.GetModuleHandleW(null);
    Globals.hinst = hinst;
    Globals.dpi = ui.systemDpi();
    const wc = win.WNDCLASSEXW{
        .cbSize = @sizeOf(win.WNDCLASSEXW),
        .style = 0,
        .lpfnWndProc = wndProc,
        .cbClsExtra = 0,
        .cbWndExtra = 0,
        .hInstance = hinst,
        .hIcon = ui.loadAppIcon(hinst, ui.px(48, Globals.dpi)),
        .hCursor = win.LoadCursorW(null, @ptrFromInt(win.IDC_ARROW)),
        .hbrBackground = win.CreateSolidBrush(ui.col_bg),
        .lpszMenuName = null,
        .lpszClassName = wnd_class_name,
        .hIconSm = ui.loadAppIcon(hinst, ui.px(16, Globals.dpi)),
    };
    _ = win.RegisterClassExW(&wc);
    const title = win.wideZ(alloc, "Yard 卸载") catch {
        runWorkerThread();
        return;
    };
    defer alloc.free(title);
    const hwnd = win.CreateWindowExW(
        upd_ex_style,
        wnd_class_name,
        title.ptr,
        upd_style,
        0,
        0,
        ui.px(UPD_W, Globals.dpi),
        ui.px(UPD_H, Globals.dpi),
        null,
        null,
        hinst,
        null,
    ) orelse {
        // Fallback: headless worker without UI.
        runWorkerThread();
        return;
    };
    Globals.hwnd = hwnd;
    Globals.hwnd_atomic.store(@intFromPtr(hwnd), .release);
    Globals.dpi = ui.windowDpi(hwnd);
    Globals.app_icon = ui.loadAppIcon(hinst, ui.px(UPD_ICON, Globals.dpi));
    ui.setWindowIcons(hwnd, hinst, Globals.dpi);
    ui.applyWin11Chrome(hwnd);
    ui.centerWindow(hwnd, ui.px(UPD_W, Globals.dpi), ui.px(UPD_H, Globals.dpi), upd_style, upd_ex_style, Globals.dpi);
    _ = win.ShowWindow(hwnd, win.SW_SHOW);
    _ = win.UpdateWindow(hwnd);
    _ = win.SetForegroundWindow(hwnd);

    const th = std.Thread.spawn(.{ .stack_size = 1024 * 1024 }, runWorkerThread, .{}) catch {
        runWorkerThread();
        return;
    };
    th.detach();

    var msg: win.MSG = undefined;
    while (win.GetMessageW(&msg, null, 0, 0) > 0) {
        _ = win.TranslateMessage(&msg);
        _ = win.DispatchMessageW(&msg);
    }
    _ = io;
}

fn parseArgs(alloc: std.mem.Allocator, args: []const []const u8) !Options {
    var o = Options{};
    var i: usize = 1;
    while (i < args.len) : (i += 1) {
        const a = args[i];
        if (std.mem.eql(u8, a, "--uninstall")) {
            // The only mode; accepted for compatibility with the registry command.
        } else if (std.mem.eql(u8, a, "--quiet")) {
            o.quiet = true;
        } else if (std.mem.eql(u8, a, "--purge")) {
            o.purge = true;
        } else if (std.mem.eql(u8, a, "--from-temp")) {
            o.from_temp = true;
        } else if (std.mem.eql(u8, a, "--root") and i + 1 < args.len) {
            i += 1;
            o.root = try alloc.dupe(u8, args[i]);
        } else if (std.mem.eql(u8, a, "--help") or std.mem.eql(u8, a, "-h")) {
            return error.HelpRequested;
        } else {
            return error.UnknownArgument;
        }
    }
    return o;
}

pub fn main(init: std.process.Init) !void {
    const arena = init.arena.allocator();
    const io = init.io;
    const args = try init.minimal.args.toSlice(arena);
    Globals.io = io;
    Globals.alloc = arena;
    ui.initDpiAndGdiplus();

    var opts = parseArgs(arena, args) catch |err| {
        if (err == error.HelpRequested) return;
        return err;
    };
    if (opts.root.len == 0) {
        opts.root = rootFromSelf(arena) orelse return error.InvalidArguments;
    }
    Globals.opts = opts;

    // Relocate away from <root> so the install tree can be deleted while this runs.
    if (!opts.from_temp) {
        var eff_args: std.ArrayList([]const u8) = .empty;
        try eff_args.appendSlice(arena, args);
        var has_root = false;
        for (args) |a| {
            if (std.mem.eql(u8, a, "--root")) {
                has_root = true;
                break;
            }
        }
        if (!has_root) {
            try eff_args.append(arena, "--root");
            try eff_args.append(arena, opts.root);
        }
        if (relocateToTemp(io, arena, eff_args.items) catch |err| blk: {
            logLine(@errorName(err));
            break :blk false;
        }) {
            return;
        }
    } else {
        cleanupOldTempUninstallers(io, arena);
    }

    if (opts.quiet) {
        runWorkerThread();
        if (Globals.failed) std.process.exit(1);
        return;
    }
    runProgressWindow(io, arena);
    if (Globals.failed) std.process.exit(1);
}
