//! Neo Yard native Windows release tools (Win32 GUI, no libc):
//!   zig build -Doptimize=ReleaseFast --prefix <dir>
//! installs `bin/yard-installer.exe`, `bin/yard-uninstaller.exe` and
//! `bin/yard-release-tool.exe` under `<dir>`.
//!
//! App updates are handled by NSH's own updater (`nsh-updater` crate + `nsh
//! update-manifest`); these tools only build the self-extracting installer
//! (`yard-installer.exe` + NFPKG01 payload + 56-byte footer) and the
//! uninstaller helper shipped inside the app (`nsh\assets\helper\yard-uninstaller.exe`).

const std = @import("std");

pub fn build(b: *std.Build) void {
    const target = b.standardTargetOptions(.{
        .default_target = .{
            .cpu_model = .baseline,
        },
    });
    const optimize = b.standardOptimizeOption(.{});
    const strip = b.option(bool, "strip", "Strip debug symbols") orelse false;

    // Shared Win32/GDI+ helpers + NFPKG01 archive reader for all three tools.
    const tool_common_mod = b.addModule("tool_common", .{
        .root_source_file = b.path("common/root.zig"),
        .target = target,
        .optimize = optimize,
    });

    const gui_libs = .{ "user32", "gdi32", "comctl32", "shell32", "ole32", "advapi32", "dwmapi", "gdiplus" };

    // Installer stub (Win32 GUI, self-extracting, --silent supported).
    const installer_mod = b.createModule(.{
        .root_source_file = b.path("installer/main.zig"),
        .target = target,
        .optimize = optimize,
        .strip = strip,
        .imports = &.{.{ .name = "tool_common", .module = tool_common_mod }},
    });
    inline for (gui_libs) |lib| {
        installer_mod.linkSystemLibrary(lib, .{});
    }
    installer_mod.addWin32ResourceFile(.{ .file = b.path("common/app.rc") });
    const installer_exe = b.addExecutable(.{
        .name = "yard-installer",
        .root_module = installer_mod,
    });
    installer_exe.subsystem = .windows;
    const install_installer = b.addInstallArtifact(installer_exe, .{});
    b.getInstallStep().dependOn(&install_installer.step);

    // Uninstaller helper (Win32 GUI progress window, --quiet supported).
    const uninstaller_mod = b.createModule(.{
        .root_source_file = b.path("uninstaller/main.zig"),
        .target = target,
        .optimize = optimize,
        .strip = strip,
        .imports = &.{.{ .name = "tool_common", .module = tool_common_mod }},
    });
    inline for (gui_libs) |lib| {
        uninstaller_mod.linkSystemLibrary(lib, .{});
    }
    uninstaller_mod.addWin32ResourceFile(.{ .file = b.path("common/app.rc") });
    const uninstaller_exe = b.addExecutable(.{
        .name = "yard-uninstaller",
        .root_module = uninstaller_mod,
    });
    uninstaller_exe.subsystem = .windows;
    const install_uninstaller = b.addInstallArtifact(uninstaller_exe, .{});
    b.getInstallStep().dependOn(&install_uninstaller.step);

    // Release helper: pack the NFPKG payload and append it to the stub.
    const release_tool_mod = b.createModule(.{
        .root_source_file = b.path("release_tool.zig"),
        .target = target,
        .optimize = optimize,
        .strip = strip,
        .imports = &.{.{ .name = "tool_common", .module = tool_common_mod }},
    });
    const release_tool_exe = b.addExecutable(.{
        .name = "yard-release-tool",
        .root_module = release_tool_mod,
    });
    const install_release_tool = b.addInstallArtifact(release_tool_exe, .{});
    b.getInstallStep().dependOn(&install_release_tool.step);
}
