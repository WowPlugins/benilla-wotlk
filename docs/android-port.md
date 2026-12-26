# benilla-wotlk 的 Android 移植方案

归档日期：2026-12-25。依据：对 `G:\benilla-twow`（benilla 的 TurtleWoW fork，已做移动端移植）
的实际实现分析，关键结论均出自其源码注释中记录的实测与编译验证。

## 目标

把 benilla-wotlk（Rust + Bevy 的 3.3.5a (build 12340) 客户端）移植到 Android（aarch64），
复用 benilla-twow 已验证的方案，不引入 Gradle，桌面构建零回归。

## 一、benilla-twow 方案的核心（三块）

### 1. 新增 `benilla-android` crate（cdylib 入口）

- `crate-type = ["cdylib"]`，`#[bevy::prelude::bevy_main] fn main()`。
- **不要手写 `android_main`**：手写会猜错模块路径（`bevy::android`，不是 `bevy::winit`），
  `bevy_main` 宏从 `fn main()` 生成全部 plumbing（no_mangle 导出、`AndroidApp` 句柄、
  `bevy::android::ANDROID_APP` 静态）。宏要求函数名恰好是 `main`，且 `main()` 不得带返回值
  （返回 `AppExit` 会编译失败，用 `let _ =` 丢弃）。
- 唯一职责：任何东西读取环境变量之前设置两个变量，然后调用与桌面 shim 相同的
  `benilla_app::run(BuildId {...})`：

```text
WOW_DATA      = /sdcard/Android/media/<包名>/WOWDATA
BENILLA_HOME  = /sdcard/Android/media/<包名>/benilla-config
```

- 数据目录选 `Android/media/<包名>` 而非 `Android/data`（实测：Android 11+ 起
  `Android/data` 在存储层对一切非本应用封锁，文件管理器进不去；`Android/media` 与
  `Android/obb` 是仅有的两个豁免子树，免存储权限且真实可达）。
- 路径直接拼 `/sdcard/Android/media/<package>`，不走 `Context.getExternalMediaDirs()`：
  `android-activity` 0.6.1 未绑定该调用，走它要手写 JNI。
- `wotlk` 免费获得对等行为：`benilla_formats::wow_data()` 的第一候选就是 `$WOW_DATA`，
  `$BENILLA_HOME` 设了则插件目录解析到 `<BENILLA_HOME>\Interface\AddOns\`。

### 2. Bevy feature 精确拆分（防 feature 冲突）

- workspace 层显式拆解 bevy 的 `default_platform`，移除其中 `android-game-activity` 一项，
  其余原样保留（`std, android_shared_stdcxx, bevy_gilrs, bevy_winit, default_font,
  multi_threaded, webgl2, x11, wayland, sysinfo_plugin`）。
- `benilla-app` 在 `cfg(target_os = "android")` 下启用 bevy 的 `android-native-activity`。
- 原因：cargo 对同一依赖在同一版本处的 feature 取并集，两处都开着会让
  `android-activity` 0.6.1 直接拒绝编译
  （`The "game-activity" and "native-activity" features cannot be enabled at the same time`）。

### 3. `cargo-apk` 打包（无 Gradle）

- `[package.metadata.android]` 就是 AndroidManifest.xml 的唯一来源（cargo-apk 0.10 没有
  manifest 合并步骤，`<uses-permission>` 只认这里列出的条目），形状对齐 bevy 官方
  `examples/mobile`。关键字段：

| 字段 | 值 | 原因 |
|---|---|---|
| `build_targets` | `["aarch64-linux-android"]` | 第一遍只做 aarch64，armv7 缓后 |
| `min_sdk_version` | **26** | cpal 的 Android 后端无条件链接 `-laaudio`，AAudio 自 API 26 才进 NDK sysroot；低于 26 必报 `unable to find library -laaudio`。wotlk 的音频走 kira（同样落 cpal），此下限照单全收 |
| `target_sdk_version` | 31 | 对齐 bevy 官方 example 的已知可用值，验证后再抬 |
| `uses_permission` | `android.permission.INTERNET`、`ACCESS_NETWORK_STATE` | 登录走裸 TCP socket，无此权限 `socket()` 直接 EACCES；cargo-apk 不会从任何依赖自动合并权限 |
| `strip` | `"strip"` | 去符号缩 APK |
| `assets`/`resources` | 不设 | benilla 的资产要么 `include_dir` 编进二进制，要么运行时读 `WOWDATA`/`benilla-config`，没有要打包的 assets 文件夹 |

## 二、wotlk 移植步骤

| # | 内容 | 来源 |
|---|---|---|
| 1 | 新建 `crates/benilla-android`（cdylib，`bevy_main`，设 env 后调 `benilla_app::run`），包名 `com.benilla.wotlk`，`BuildId` 对齐 wotlk 字段 | 抄 twow，改包名 |
| 2 | workspace `Cargo.toml` 拆 bevy `default_platform`，去掉 `android-game-activity` | 抄 twow |
| 3 | `benilla-app` 加 `android-native-activity` 的 target cfg | 抄 twow |
| 4 | 数据/插件路径解析 | 不改，走 `$WOW_DATA`/`$BENILLA_HOME` |
| 5 | `cargo apk build/run` 真机验证 | 见下 |

注意：两个仓库各自 vendor 的 crates（wotlk patch 了 kira、bevy_render、bevy_ecs 等）互不
搬运，各留各的。twow 的 `inilla-core`/`inilla-platform`/`inilla-ios` 是它的平台抽象层，
基础移植不依赖它们。

```plantuml
@startuml
skinparam defaultTextAlignment center

package "benilla-wotlk workspace" {
  [benilla (bin)] as desktop #LightBlue
  [benilla-android (cdylib)\nbevy_main + 设 env] as android #LightGreen
  [benilla-app]
  [benilla-formats]
}

cloud "Android 11+ 设备" {
  folder "/sdcard/Android/media/com.benilla.wotlk" {
    folder "WOWDATA (客户端 Data)" as wowdata
    folder "benilla-config" as home
  }
}

desktop --> benilla-app : cargo dev / play
android --> benilla-app : cargo apk build\n(WOW_DATA / BENILLA_HOME)
benilla-app --> benilla-formats
benilla-formats --> wowdata : $WOW_DATA 第一候选
benilla-formats --> home : $BENILLA_HOME\n(Interface\\AddOns\\)
@enduml
```

## 三、测试路径（PC 上现在就能做第一层）

### 第一层：代码正确性（PC 完全可验证，无需手机）

```powershell
cargo check          # 桌面构建零回归
cargo dev            # 桌面运行正常
rustup target add aarch64-linux-android
cargo check -p benilla-android --target aarch64-linux-android
                     # 编译通过 = feature 组合、cfg 分层全对
```

### 第二层：真机运行

```powershell
cargo install cargo-apk
# 另需 Android NDK（ANDROID_NDK_HOME 指向它，见下节）
cargo apk build -p benilla-android
cargo apk run -p benilla-android   # USB 连接真机
```

### 编译环境与已踩过的坑（本机实测，2026-12-25）

**NDK 安装**（清华/TUNA 镜像没有 NDK，用腾讯镜像直下，不走代理）：

```powershell
curl.exe -sSL -o "$env:TEMP\android-ndk-r28b-windows.zip" `
    "https://mirrors.cloud.tencent.com/AndroidSDK/android-ndk-r28b-windows.zip"
New-Item -ItemType Directory -Force "$env:LOCALAPPDATA\Android\Sdk\ndk"
tar -xf "$env:TEMP\android-ndk-r28b-windows.zip" -C "$env:LOCALAPPDATA\Android\Sdk\ndk"
Rename-Item "$env:LOCALAPPDATA\Android\Sdk\ndk\android-ndk-r28b" "28.2.13676358"
```

**每次跑 aarch64 编译前设三个环境变量**（PowerShell）：

```powershell
$env:ANDROID_NDK_HOME = "$env:LOCALAPPDATA\Android\Sdk\ndk\28.2.13676358"
$env:CC_aarch64_linux_android = "$env:ANDROID_NDK_HOME\toolchains\llvm\prebuilt\windows-x86_64\bin\aarch64-linux-android26-clang.cmd"
$env:AR_aarch64_linux_android = "$env:ANDROID_NDK_HOME\toolchains\llvm\prebuilt\windows-x86_64\bin\llvm-ar.exe"
```

（API 26 与 `min_sdk_version` 一致；`cargo apk build` 时 cargo-apk 自己定位 NDK，此设置主要为裸 `cargo check`/`cargo build` 服务。`cargo apk build` 只需前两个；裸 `cargo check/build --target aarch64-linux-android` 还需第三个 `AR_aarch64_linux_android`——某依赖的 build script 要归档目标平台的静态库，cc-rs 不猜 `AR_<triple>`，缺了报 `unable to find library -lstdc++` 一类的链接器错。r28 的 bin 里没有按 triple 命名的 ar，统一用 `llvm-ar.exe` 带目标参数即可。）

**坑位与现象**：

1. `cargo check` 不做最终链接，所以 check 本身不需要 NDK linker；但 workspace 里的
   C 源码（`blake3` 的 neon、vendored `mlua-sys` 的 Lua 5.1）在 build script 里走 `cc` 编译，
   **需要 NDK clang**——没有 NDK 时 `cargo check` 也会挂在 `cc-rs: failed to find tool` 上。
2. `cc` 对 android target 的自动发现有两套查找名：新版找 `<triple><api>-clang.cmd`
   （带 API 后缀，NDK r28 的 bin 里有），旧路径找裸的 `<triple>-clang`（r28 **没有**这个
   名字）。`blake3` 走前者、`mlua-sys` 走后者——把 bin 目录加进 PATH 只能救前者；裸名必须
   用 `CC_aarch64_linux_android` 显式指定（见上）。
3. **假警报**：`mlua-sys` 的 `cargo:warning=Compiler family detection failed due to error:
   ToolNotFound` 在环境变量没生效时**不是致命错误**——它探测编译器 family 失败后会回退用
   默认参数继续编译，Lua 照样能编出来。日志里出现这批 warning 不必紧张，看最终 exit code。
4. `rustup target add aarch64-linux-android` 先装好；首次 aarch64 编译是全依赖树冷编译，
   几十分钟量级，一次性成本。
5. **16GB 内存机器必须限并行度**：workspace 的 dev profile 是 `opt-level=3 + codegen-units=1`，
   每个 Bevy crate 的 codegen 内存峰值数 GB，cargo 按核数并行时 `rustc-LLVM ERROR: out of
   memory` 直接炸掉（实测挂在 `bevy_window`，报 `STATUS_ILLEGAL_INSTRUCTION`，16GB 内存 /
   6 核）。构建前设 `CARGO_BUILD_JOBS=2`。注意 **cargo-apk 不认 `-j`**（`apk build` 的参数
   表里没有它），必须走环境变量。
6. **target_sdk 对齐已装平台**：cargo-apk 报 `Platform 31 is not installed` 时，装新
   platform 或把 `[package.metadata.android.sdk] target_sdk_version` 改成本机 SDK 已有的
   （本机装了 android-34/37，没有 31，故用 34）。target_sdk 只声明运行时行为，向上抬安全；
   `min_sdk_version` 26 不动。
7. **数据里的 `alternate.MPQ` 必须移走**：国服客户端 Data 顶层的 `alternate.MPQ` 在
   `mount_order` 的 unsupported 列表里（参考客户端用专有机制挂载它，benilla 不实现），命中
   即整个 patch chain 拒开，黑屏。手机上用 adb 改名即可：
   `adb shell mv .../WOWDATA/alternate.MPQ alternate.MPQ.bak`。同理排除假 MPQ
   （`patch-zhCN-1.MPQ` 是 ZIP）和国服的 `Patch-N.MPQ`、`patch-zhCN-M.MPQ`。
8. **跑 benilla-app / benilla-world 的测试必须 `--test-threads=2`**：默认 6 线程时每个
   测试进程都持有完整 App，内存压力叠加触发 OOM，且 OOM 处理器递归崩溃被误报成
   `StackOverflowException`——报错与真实原因无关，先降线程再排查。
9. **rustc 崩溃会留僵尸进程**：本机 OOM 杀掉的 rustc.exe 可能不退出（实测残留一个占
   9GB 工作集），此后每次重试编译都连带 OOM（报 `0xc0000409`/`0xc000001d`，看似代码
   问题）。重试前先 `Get-Process rustc,cargo` 检查，残留则 `Stop-Process` 清掉——
   内存恢复后同一份代码就能编过。
10. **并行度**：Android 交叉编译用 `CARGO_BUILD_JOBS=2`（见坑 5）；桌面本机编译/测试
    实测 `CARGO_BUILD_JOBS=5` 稳定可用（2026-12 本机 16GB / 6 核），比默认按核数并行
    留有余量。两套都走环境变量，`cargo-apk` 不认 `-j`。
11. **工具链环境**：rustup 直连 `static.rust-lang.org` 在大陆网络会挂起，配 rsproxy.cn
    或 TUNA 镜像；本机若有代理（如 Clash 端口 7897）但未运行，cargo 拉依赖会失败，
    需清掉代理环境变量与 git 全局代理。

**真机验证结果（2026-12-25，红米 K90 / 澎湃 OS 4 / Android 17 / Adreno 830 Vulkan）**：
APK 安装、NativeActivity 启动、Vulkan 渲染（1156x2510）、kira 音频、Lua UI VM、MPQ
patch chain、横竖屏自适应全部工作；WLK 登录界面带主题曲正常显示。遗留：音频线程
`SCHED_FIFO` 被沙盒拒绝，偶发 underrun；`ZYKai_T` 字体 shaping 小 bug。

**验证结果（第 1~3 步完成时）**：`cargo check -p benilla-android --target
aarch64-linux-android --no-default-features` 通过；桌面 `cargo check --workspace` 通过
（bevy feature 拆分在桌面 target 上集合等价，零重编零回归）。

数据：把客户端 `Data` 目录的 MPQ 拷到手机
`/sdcard/Android/media/com.benilla.wotlk/WOWDATA/`（全量 10GB+，留足存储）。

模拟器不建议：Bevy/wgpu 要 Vulkan，主流模拟器的 Vulkan 实现残缺。

首跑验证重点（平台敏感两处）：Vulkan 渲染、kira/cpal 音频（API 26 下限）。
另外 wotlk 国服客户端的假 MPQ 问题（如 `patch-zhCN-1.MPQ` 实为 ZIP）同样会在手机上触发，
Data 拷过去之前先把非 MPQ 文件改名隔离。

```plantuml
@startuml
start
:步骤 1-3\n(benilla-android crate + feature 拆分);
:PC: cargo check + cargo dev\n(桌面零回归);
:PC: cargo check --target aarch64-linux-android\n(交叉编译检查);
fork
  :PC: cargo apk build 出 APK;
fork again
  :手机: 拷 MPQ 到\nAndroid/media/.../WOWDATA;
end fork
:真机: cargo apk run;
:验证 Vulkan 渲染 + 音频;
if (报 not an MPQ archive?) then (是)
  :改名隔离假 MPQ\n(zip 头 PK\x03\x04);
  :重跑;
else (否)
endif
:基础移植完成;
note right: 手柄见第四节，二期
stop
@enduml
```

## 四、手柄支持（现状与规划）

| 平台 | 现状 |
|---|---|
| wotlk 桌面 | 明确禁用：`boot.rs` `.disable::<bevy::gilrs::GilrsPlugin>()`，3.3.5a 只有键鼠绑定 |
| twow 桌面 | gilrs 后端 |
| twow iOS | GameController 框架轮询（`inilla-platform/gamepad.rs`） |
| twow Android | **无后端**，`poll` 恒空 |
| wotlk Android | 移植后默认不支持 |

规划（三期递进）：

1. **基础移植**先落地（不含手柄），真机验证渲染与音频。
2. 把 twow 的 `inilla-core/pad.rs`（平台无关的手柄状态 + PadMapper，WoW Forever 布局：
   左摇杆移动、右摇杆视角、L3 自动跑、LB/RB 切目标、扳机 modifier 分层 32 键、radial
   menu、虚拟光标）搬进 wotlk，桌面端启用 gilrs——PC 版先支持手柄，映射先在 PC 调好。
3. 写 Android 手柄后端（NativeActivity 事件流转 `PadState`；gilrs 在 Android 沙盒里读不了
   `/dev/input`，是死路）。过渡期可用 MyGamepadEm 链路：手柄 → 触摸注入 / 生成的 addon →
   benilla 的 Lua VM。

```plantuml
@startuml
left to right direction
actor "手柄" as pad
rectangle "Android 设备" {
  package "路径 A（二期）" {
    [NativeActivity\n事件流] as na
    [PadMapper\n(搬自 twow pad.rs)] as mapper
    [WoW 命令派发\n(latch/Lua/host)] as dispatch
  }
  package "路径 B（过渡）" {
    [MyGamepadEm] as mge
    [触摸注入 / addon] as inj
    [benilla Lua VM] as lua
  }
}
pad --> na : USB/蓝牙
pad --> mge
na --> mapper : PadState
mapper --> dispatch
mge --> inj
inj --> lua
@enduml
```

## 五、坑位清单（twow 注释里实测踩过的）

1. `bevy_main` 的函数必须叫 `main`、无返回值；`ANDROID_APP` 在 `bevy::android` 不在
   `bevy::winit`。
2. `game-activity` 与 `native-activity` feature 并存直接编译失败（cargo feature 并集）。
3. `min_sdk_version` 必须 ≥ 26（cpal 硬链接 `-laaudio`）。
4. `INTERNET` 权限必须显式声明（cargo-apk 无 manifest 合并，依赖带不进来）。
5. 数据目录用 `Android/media/<包名>`，不用 `Android/data`（Android 11+ 存储封锁）。
6. wotlk 的国服客户端有假 MPQ（ZIP 头），benilla 的 chain 开一个坏 archive 即整体失败
   （比参考客户端严格，`chain.rs` 注明的 deviation）——拷数据前先清理。

## 六、触摸输入层（2026-12-25 自 twow 移植）

### 背景

首版 APK 渲染/音频/Lua VM 全通，但触摸无效：登录屏点输入框、设置按钮全无反应。
原因：wotlk 没有任何触摸→UI 指针/点击的桥；Bevy 的 `Touches` 与 UI 输入路径完全脱节。

twow 的教训（`touch/mod.rs` 模块文档记录的三个同源症状）：触摸若"当作鼠标光标"接进 UI
路径（每次取"当前按着的那个触摸"），抬指帧 touch 已移入 just-released 集合、
`iter()` 取不到、`cursor_position()` 又是 None，release 半边永远派发不出去 →
点击要狂点才中、第二根手指搭着反而"修好"、时序决定成败。解法是**给触摸独立通道 +
每指一次性角色仲裁**：

| 角色 | 判定（touchdown 时定死，不迁移） | 驱动 |
|---|---|---|
| Joystick | 左下角摇杆区（先测，防全屏透明 frame 抢拇指） | `TouchMove` → 移动 |
| Ui | 落点在 mouse-enabled UI frame 上（`hit_test` 且非 world frame） | `TouchPointer` → UI 指针 + tap→左键 |
| Look | 其余 | `TouchLook` → 视角（1 指转身=右键、2+ 指轨道=左键） |

### wotlk 侧架构差异（与 twow 不同，不能照抄接入点）

twow（1.12 fork）的 UI 输入走 `records.rs`（WindowEvent→InputRecords）；wotlk 走
`bindings::run_input_pass`（UiPress set，exclusive，`Taken` 消息流）；twow 的移动解码
`move_axes` 在 wotlk 不存在（绑定驱动：`bind W MOVEFORWARD` → Lua `MoveForwardStart` →
held 位）。故接入点全部换锚：

| twow 的点 | wotlk 的落点 |
|---|---|
| `touch/` 仲裁器（原样搬） | `touch/mod.rs`+`touch/joystick.rs`；排序改为 `Update` 内 `before(bindings::run_input_pass)` |
| `cursor.or(touch_pointer.pos)` | `UiWalk::begin`：`cursor.or(touch).or_else(hover_probe_point)` |
| records 注入 tap→Button(Left) | `run_input_pass` 事件收集后追加 `Taken::Button(Left, Pressed/Released)` |
| `move_axes(…, &TouchMove, …)` | `BindingsState` 新增 `TouchAxes`，`pressed()` 叠加移动四位、`control_word()` 叠加含 look 两位；**只进 held 态、不产生绑定边沿**（autorun/cast 取消读按键边沿，摇杆不触发，与 twow 的语义一致） |
| `run_look_session(…, &TouchLook, …)` | 1 指→word 位 `0x1`（右键转身）、2+ 指→`0x2`（左键轨道）；上升沿 `engage_look_in_call`，下降沿由 `run_look_session` 的 word 门自动 disengage（与松开鼠标键同路径，含 keep-smoothing）；delta 以 `Taken::Look` 注入，复用 relative_move 的 pitch/pivot/vehicle 全套 |
| lanes guard、inilla harness | wotlk 无对应设施，跳过 |
| `TouchWorldTap` | twow 本身未消费（world tap 选择未实现），保留消息定义不消费 |

### 新增/改动文件

- `crates/benilla-app/src/touch/{mod.rs,joystick.rs}`：仲裁器 + 悬浮摇杆（bevy_ui 画，
  不进 FrameXML：不吃点击、TOGGLEUI 下存活、角色屏就能动）。摇杆区/半径/死区/灵敏度/
  tap 判定全部 `WOW_TOUCH_*` 环境变量可调；总开关 `WOW_TOUCH=1` 可在桌面触屏测试，
  Android 默认开。
- `bindings.rs`：`TouchAxes` 结构 + `set_touch_axes`；`pressed()`/`control_word()` 叠加。
- `bindings.rs::run_input_pass`：头部触摸段（同步 axes、engage 视角、注入 tap/Look）。
- `ui_script/input.rs`：`PointerFeed` 加 `touch`，`begin` 指针来源接 `TouchPointer`。
- `game_plugins.rs`：`TouchPlugin` 注册（android_keyboard 之后）。

### 桌面零回归说明

`JoystickCfg::enabled` 非 Android 默认关：`classify_touches` 早退，`TouchMove`/
`TouchLook`/`TouchPointer` 全为 default，注入的 `Taken::Button`/`Taken::Look` 永远不发，
`TouchAxes` 全 false，`pressed()`/`control_word()` 与改动前逐位等价。手写测试
（dead-zone 重标定、8 向输出、路径长 tap 判定等 5 条）随模块搬入。
