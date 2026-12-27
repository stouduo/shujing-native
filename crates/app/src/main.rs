#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod appbar;
mod designer;
mod er;
mod export;
mod grid;
mod icons;
mod kafka;
mod kv_console;
mod modals;
mod mqtt_console;
mod net;
mod query;
mod rabbit;
mod redis;
mod sessions;
mod sidebar;
mod sql_highlight;
mod structure;
mod table_view;
pub mod toolbox;
mod theme;
mod welcome;

#[cfg(test)]
mod render_test;

use app::ShujingApp;

fn main() {
    #[cfg(target_os = "macos")]
    {
        ensure_installed_from_dmg();
        force_appearance(true);
    }
    eframe::run_native(
        "数镜",
        native_options(),
        Box::new(|cc| Ok(Box::new(ShujingApp::new(cc)))),
    )
    .expect("eframe 启动失败");
}

/// 渲染后端:显式开关(renderer-glow / renderer-wgpu feature)优先,没开开关才按平台默认
/// (macOS=wgpu / 其余=glow)。不靠 eframe 的默认推导:两个 feature 都开时它选 wgpu,
/// 平台语义就漂了。排查某台机器上的渲染问题时要 glow 对照包,靠的就是这个开关:
/// cargo build --release -p shujing-app --features renderer-glow
pub(crate) fn native_renderer() -> eframe::Renderer {
    #[cfg(feature = "renderer-glow")]
    {
        eframe::Renderer::Glow
    }
    #[cfg(all(not(feature = "renderer-glow"), feature = "renderer-wgpu"))]
    {
        eframe::Renderer::Wgpu
    }
    #[cfg(not(any(feature = "renderer-glow", feature = "renderer-wgpu")))]
    {
        #[cfg(target_os = "macos")]
        {
            eframe::Renderer::Wgpu
        }
        #[cfg(not(target_os = "macos"))]
        {
            eframe::Renderer::Glow
        }
    }
}

/// Apple Silicon 的集成 GPU 能直接读取映射的顶点和索引。保留 eframe 的设备限制、
/// 后端选择和环境设置，只在适配器明确支持时申请可映射的主缓冲区。
#[cfg(target_os = "macos")]
fn mac_wgpu_options() -> eframe::egui_wgpu::WgpuConfiguration {
    use eframe::egui_wgpu::{wgpu, WgpuConfiguration, WgpuSetup};
    let mut options = WgpuConfiguration {
        desired_maximum_frame_latency: Some(1),
        ..Default::default()
    };
    if cfg!(target_arch = "aarch64")
        && !std::env::var("SHUJING_WGPU_UPLOAD").is_ok_and(|v| v == "staging")
    {
        if let WgpuSetup::CreateNew(setup) = &mut options.wgpu_setup {
            let original = setup.device_descriptor.clone();
            setup.device_descriptor = std::sync::Arc::new(move |adapter| {
                let mut desc = original(adapter);
                let info = adapter.get_info();
                if info.backend == wgpu::Backend::Metal
                    && info.device_type == wgpu::DeviceType::IntegratedGpu
                    && adapter
                        .features()
                        .contains(wgpu::Features::MAPPABLE_PRIMARY_BUFFERS)
                {
                    desc.required_features |= wgpu::Features::MAPPABLE_PRIMARY_BUFFERS;
                }
                desc
            });
        }
    }
    options
}

/// eframe 启动参数集中在这,内存预算由测试盯着(native_options_pin_renderer_and_swapchain):
/// desired_maximum_frame_latency=1 把 CAMetalLayer 的 drawable 钉在 2 张——默认值在持续
/// 重绘时会多占第 3 张整窗表面且不归还(2026-12-07 实测 +18MB @1360×860,全屏按面积放大)
pub(crate) fn native_options() -> eframe::NativeOptions {
    // 不设置时 eframe 会使用默认的 egui “e” 图标(就是 Dock 里看到的那个)
    let app_icon =
        eframe::icon_data::from_png_bytes(include_bytes!("../../../assets/AppIcon-128.png"))
            .expect("加载应用图标失败");
    eframe::NativeOptions {
        renderer: native_renderer(),
        // wgpu_options 字段被 eframe 门在 wgpu feature 后:非 mac(glow)平台没有该字段
        #[cfg(target_os = "macos")]
        wgpu_options: mac_wgpu_options(),
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1360.0, 860.0])
            .with_min_inner_size([1024.0, 640.0])
            .with_title("数镜")
            .with_icon(std::sync::Arc::new(app_icon)),
        ..Default::default()
    }
}

/// macOS:强制 NSApp 外观随应用主题(标题栏/红绿灯区同色,eframe 未暴露该能力)
#[cfg(target_os = "macos")]
pub fn force_appearance(dark: bool) {
    use objc2::msg_send;
    use objc2::runtime::{AnyClass as Class, AnyObject};
    // 主题轮询线程没有 AppKit 事件循环，调用结束即释放临时 NSString。
    objc2::rc::autoreleasepool(|_| unsafe {
        let app_name = c"NSApplication";
        let Some(cls) = Class::get(app_name) else {
            return;
        };
        let app: *mut AnyObject = msg_send![cls, sharedApplication];
        if app.is_null() {
            return;
        }
        let ns_name = c"NSString";
        let Some(nsstring) = Class::get(ns_name) else {
            return;
        };
        let name: *mut AnyObject = {
            msg_send![nsstring, stringWithUTF8String: if dark { c"NSAppearanceNameVibrantDark".as_ptr() } else { c"NSAppearanceNameAqua".as_ptr() }]
        };
        let ap_name = c"NSAppearance";
        let Some(appearance_cls) = Class::get(ap_name) else {
            return;
        };
        let appearance: *mut AnyObject = msg_send![appearance_cls, appearanceNamed: name];
        if !appearance.is_null() {
            let _: () = msg_send![app, setAppearance: appearance];
        }
    })
}

/// 读系统外观偏好(AppleInterfaceStyle;UserDefaults 读的是系统全局值,
/// 不受本进程 setAppearance 强制的影响)
#[cfg(target_os = "macos")]
pub fn system_prefers_dark() -> bool {
    use objc2::msg_send;
    use objc2::runtime::{AnyClass as Class, AnyObject};
    // 主题轮询线程没有 AppKit 事件循环，调用结束即释放临时 NSString。
    objc2::rc::autoreleasepool(|_| unsafe {
        let Some(cls) = Class::get(c"NSUserDefaults") else {
            return false;
        };
        let defaults: *mut AnyObject = msg_send![cls, standardUserDefaults];
        if defaults.is_null() {
            return false;
        }
        let Some(nsstring) = Class::get(c"NSString") else {
            return false;
        };
        let key: *mut AnyObject = {
            msg_send![nsstring, stringWithUTF8String: c"AppleInterfaceStyle".as_ptr()]
        };
        let style: *mut AnyObject = msg_send![defaults, stringForKey: key];
        if style.is_null() {
            return false; // 未设置 = 浅色
        }
        let dark_str: *mut AnyObject = {
            msg_send![nsstring, stringWithUTF8String: c"Dark".as_ptr()]
        };
        let is_dark: bool = msg_send![style, isEqualToString: dark_str];
        is_dark
    })
}

#[cfg(not(target_os = "macos"))]
pub fn system_prefers_dark() -> bool {
    false
}

/// 从 DMG 挂载卷直接运行时:自动安装到 /Applications 并以正式身份重启(VS Code 安装器同款)
#[cfg(target_os = "macos")]
fn ensure_installed_from_dmg() {
    let Ok(exe) = std::env::current_exe() else {
        return;
    };
    if !exe.to_string_lossy().starts_with("/Volumes/") {
        return;
    }
    let Some(src_app) = exe.ancestors().nth(3) else {
        return;
    };
    let dst = std::path::Path::new("/Applications").join("数镜.app");
    // 旧命名清理(历史版本)
    let _ = std::process::Command::new("rm")
        .args(["-rf", "/Applications/数镜Native.app"])
        .status();
    let _ = std::process::Command::new("rm")
        .args(["-rf", &dst.to_string_lossy()])
        .status();
    let ok = std::process::Command::new("cp")
        .args(["-R", &src_app.to_string_lossy(), &dst.to_string_lossy()])
        .status()
        .map(|s| s.success())
        .unwrap_or(false);
    if ok {
        let _ = std::process::Command::new("open").arg(&dst).spawn();
        std::process::exit(0);
    }
}
