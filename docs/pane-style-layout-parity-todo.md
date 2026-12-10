# spark233 与原版 Pane 样式、布局及 GPUI Kit 组件对齐 TODO

基准对比仓库：`D:\code\Pane\src\Pane.App`（`Themes/Tokens.xaml`、`Themes/Controls.xaml` 与 `Views/*.xaml`） vs `D:\code\spark233\src\Pane.Rust\src`（`gpui-component 0.12.0` / `gpui_kit`）。

## 原则与约束

1. **视觉与布局基准**：窗口尺寸、分区结构、信息层级、圆角比例、间距、字体层级、语义色和交互反馈与原版 Pane 大体保持一致，不照搬 WPF 独有实现细节（如手写 Composition 动画层）。
2. **优先使用 `gpui_kit::component` 组件库**：凡 `gpui-component 0.12.0` 已提供的标准组件，一律优先采用，替换现有手搓 `div()` / 散装 `Button::ghost()`；仅在组件库缺失或有特殊渲染需求（如鼠标手势画布）时使用原生 GPUI 元素。
3. **范围说明**：
   - 本文聚焦**样式、布局与组件规范化**（功能与底层的验收继续跟踪 [pane-rust-todo.md](pane-rust-todo.md)）。
   - **桌面卡片界面**（`DesktopCardsView`、`DesktopNoteView`、`DesktopScreenshotView`、`DesktopTrafficView` 及 Explorer 桌面触发条）沿用暂缓决定，单列在文末。

### GPUI Kit 优先替换对照表

| 现有手搓模式 | 优先替换为 `gpui_kit::component` | 典型涉及文件 |
| --- | --- | --- |
| 手搓 `div().rounded(4).border_1()` 键帽 | `kbd::Kbd` | `ui/launcher_layout.rs`、`ui/launcher_ai.rs`、`super_panel.rs`、`folder_jump_view.rs` |
| 布尔设置 `Checkbox` | `switch::Switch` | `settings_view.rs`、`super_settings_view.rs`、`folder_jump_view.rs`、`gesture_views.rs`、`traffic_panel.rs` |
| 枚举选择 `Button::dropdown_menu` | `select::Select` / `tab::TabBar` / `button::ButtonGroup` | `settings_view.rs`、`super_settings_view.rs`、`gesture_views.rs`、`traffic_panel.rs` |
| 导航栏手搓 `div()` + 幽灵按钮 | `sidebar::{Sidebar, SidebarGroup, SidebarHeader, SidebarFooter, SidebarMenu, SidebarMenuItem}` | `settings_view.rs`、`notes_panel.rs`、`screenshot_panel.rs`、`file_panel.rs` |
| 扁平堆叠的设置项 `div()` | `setting::{Settings, SettingPage, SettingGroup, SettingItem}` 或 `group_box::GroupBox` + `separator::Separator` | `settings_view.rs`、`super_settings_view.rs`、`folder_jump_view.rs`、`gesture_views.rs` |
| 纯文本状态/错误 `div().text_sm()` | `alert::Alert` / `status_bar::StatusBar` | 几乎所有面板 |
| 纯文本空状态 `div()` | `empty::Empty` | `launcher_layout.rs`、`clipboard_panel.rs`、`super_panel.rs`、`file_panel.rs`、`notes_panel.rs`、`translation_panel.rs`、`dictionary_panel.rs`、`words_panel.rs`、`screenshot_panel.rs`、`traffic_panel.rs` |
| 纯文本加载提示（如 `"Waiting for AI…"`） | `spinner::Spinner` | `launcher_ai.rs`、`super_panel.rs`、`screenshot_panel.rs`、`dictionary_panel.rs`、`words_panel.rs`、`traffic_panel.rs` |
| 芯片/角标/文件类型标签/词块 | `tag::Tag`、`badge::Badge`、`button::Toggle` | `launcher_layout.rs`、`clipboard_panel.rs`、`file_panel.rs`、`words_panel.rs`、`folder_jump_view.rs`、`gesture_views.rs` |
| 手搓数字文本 `Input` + 解析 | `input::NumberInput` | `settings_view.rs`、`super_settings_view.rs`、`gesture_views.rs` |
| 键值对详情 / 多列数据表 / 分栏 | `description_list::DescriptionList`、`table::DataTable`、`resizable::*` | `file_panel.rs`、`traffic_panel.rs`、`notes_panel.rs`、`translation_panel.rs`、`screenshot_panel.rs` |
| 对话消息平铺 `div()` | `bubble::Bubble` / `message::*` | `ai_panel.rs` |
| 强调色 / 玻璃参数 / 定时时间 | `color_picker::ColorPicker`、`slider::Slider`、`time::TimeField` | `settings_view.rs`、`timer_panel.rs` |

---

## P0. 共用主题 Token、玻璃参数与窗口外壳

### 0.1 主题与设计 Token 统一
对照 `Pane/Themes/Tokens.xaml`、`Controls.xaml` 与 `app/window_host.rs`、`settings.rs`、`ui/launcher_layout.rs`：

- [x] **把 `HostSettings` 已存外观参数接入全局 `Theme`**：当前 `WindowHost::apply_appearance`（`app/window_host.rs:109-140`）已接入 `accent_color`（默认 Mist Blue `#5874c9`）、`panel_radius`（`8..=20` 并派生 `Item=max(4, panel-8)`、`Control=max(4, panel-10)`）及字号到 `Theme::global_mut(cx)`。
- [x] **统一全应用语义色与三级文字层级**：已将原版 Light/Dark 的 `Text1/Text2/Text3`、`Stroke`、`FillHover`、`FillSelected`、`FillControl`、`Danger (#E5484D)`、`Success (#2F9E5B)`、`Warning (#F5A524)` 映射到 `gpui_kit` 主题，`ui/launcher_layout.rs` 的 `Palette` 改为直接读取 `Theme::global(cx)`。
- [x] **修复硬编码深色表面**：`app/gesture_views.rs` 的手势提示浮层已改为跟随浅/深色主题并补齐边框与前景色。
- [x] **统一字号与控件高度尺度**：已在 `apply_pane_tokens` 同步 `font_size = 14px`、`mono_font_size = 12.5px` 与圆角尺度。

### 0.2 共用窗口外壳（Secondary Chrome）
原版所有二级工具窗采用统一外壳（`56px` 底边框可拖拽顶栏 + `28px` 圆形图标药丸徽章 + `32px` 图标按钮 + 可选 `38px` 底边框快捷键状态栏）。

- [x] **沉淀共用二级窗壳辅助构建器**：新增 `app/chrome.rs`（`secondary_header` / `secondary_footer`），已在 `timer_panel.rs`、`traffic_panel.rs`（连接详情）和 `plugin_views.rs`（Panel 模式）接入复用。
- [x] **补齐辅助浮窗的拖拽区与外边框**：已为 `super_settings_view.rs`、`folder_jump_view.rs`、`gesture_views.rs`、`plugin_views.rs` 补齐顶栏 `WindowControlArea::Drag`。

---

## P1. 核心高频浮窗

### 1. 启动器与附件 AI 卡片（`LauncherView.xaml` + `Controls/AiCard.xaml` vs `ui.rs`、`ui/launcher_layout.rs`、`ui/launcher_ai.rs`）

- [x] **搜索行与结果区补齐 `1px` 分隔线**：已在 `render_results` 与 `render_ai_card` 搜索行下方补齐 `1px` 分隔线 / `Separator::horizontal()`。
- [x] **搜索引擎徽章对齐**：已为 `28×28` 引擎徽章补齐右侧 `1×22` `Separator::vertical()`。
- [x] **结果行视觉层次对齐**：`MoreFiles` 改为紧凑样式 + 右侧 `Kbd::label("Tab")`；文件行右侧补齐扩展名 `Tag`，应用行右侧补齐已绑热键 `Kbd`；计算器行对齐 `py(10)` + `26px` SemiBold 结果排版。
- [x] **AI 卡片细节对齐**：等待态补齐 `Spinner::new().small()`，错误态改用 `Alert::error`。
- [x] **GPUI Kit 替换**：手搓 `key_hint()` → `Kbd::label`，QuickLink 手搓 `div()` 按钮 → `Button::ghost()` / `Button::primary()`，空结果态 → `Empty`。

### 2. 剪贴板（`ClipboardView.xaml` vs `clipboard_panel.rs`）

- [x] **内容专项渲染与视觉密度优化**：图片改为带圆角边框缩略图，十六进制色值展示 `16×16` 色块 + 等宽色值，代码片段自动切换等宽字体 `12.5px`，标签改用 `Tag` 药丸芯片（`List` 沿用 `gpui_kit` 统一行高虚拟化）。
- [x] **圆角与空态对齐**：条目圆角对齐 `cx.theme().radius_lg`（默认 `12px`），空态改用 `Empty`。

### 3. 超级面板（`SuperView.xaml` vs `super_panel.rs`）

- [x] **AI 结果区对齐 `AiCard`**：采用 `TextView::markdown` 渲染结果，补齐 `Spinner` 等待态、`260px` 独立滚动区、底部 `AI` `Tag` + `Esc` `Kbd` 与主强调色「替换」按钮。
- [x] **细节与 GPUI Kit 替换**：文件对话框标题补齐 `16px` `FolderOpen` 图标；目录数字键帽 → `Kbd`；分隔线 → `Separator::horizontal()`；空态 → `Empty`；状态/错误栏 → `Alert::info`。

### 4. 文件搜索（`FilesView.xaml` vs `file_panel.rs`）

- [x] **重构为原版三栏 + 56px 顶栏 + 38px 底栏结构**：采用 `chrome::secondary_header`（含对话框 `app_name` `Tag`、分类下拉、排序、关闭）+ 左侧 `120px` 分类栏 + 中间富化 `50px` 文件列表（图标框、父目录副标题、修改时间、人类可读大小、类型 `Tag`）+ 右侧 `268px` 可折叠预览区（`150px` 圆角缩略图框 + 元信息 + 打开/文件夹/复制路径按钮）+ `chrome::secondary_footer`（`Switch` 预览开关、`Kbd` 提示、分页与总数）；空态与错误改用 `Empty` / `Alert::error`。

---

## P2. 设置中心与辅助浮窗

### 5. 设置中心（`SettingsView.xaml` vs `settings_view.rs`、`super_settings_view.rs`、`plugin_views.rs`）

- [x] **左侧导航与顶栏升级**：保留 `216px` 侧栏，补齐顶部强调色图标徽章与拖拽区、7 个导航项图标与选中态、底部「更改会自动保存」说明；右栏顶栏补齐分区描述副标题与底部分隔线。
- [x] **补齐外观设置控件**：在常规页以圆角卡片 + `Separator` 暴露 `accent_color`（4 套原版色板）、`panel_radius`（紧凑 8 / 柔和 20 `ButtonGroup`）、`motion_speed`（`0.5x / 1.0x / 1.5x` `ButtonGroup`），修改即实时写入全局 `Theme`。
- [x] **控件规范化**：常规/模块开关与超级面板设置布尔项 `Checkbox` → `Switch`，空态 → `Empty`，状态栏 → `Alert::info`。

### 6. 文件对话框目录跳转与内联搜索（`FolderJumpView.xaml`、`DialogSearchView.xaml` vs `app/folder_jump_view.rs`）

- [x] **目录跳转弹窗升级**：按「已打开的资源管理器 / 最近目录」分组展示，每项 `40px` 双行（目录名 + 完整路径副标题）+ 右侧 `1-9` `Kbd` 键帽，空态用 `Empty`；设置页全部布尔项改为 `Switch`。
- [x] **内联搜索栏对齐**：补齐左侧搜索图标、对话框扩展名筛选 `Tag`、`Separator::vertical()` 与结果列表上方 `Separator::horizontal()`。

### 7. 鼠标手势（已移除）

2026-12-08 用户取消此功能，相关浮层、编辑器及样式验收项取消。

### 8. 托盘右键菜单与插件面板（`TrayMenuView.xaml` vs `platform/tray.rs`、`app/tray_menu.rs`、`app/plugin_views.rs`）

- [x] **托盘右键菜单改为 GPUI 自定义玻璃浮窗**：新增 [tray_menu.rs](file:///D:/code/spark233/src/Pane.Rust/src/app/tray_menu.rs)，替换 `platform/tray.rs` 的 Win32 `CreatePopupMenu`。`264px` 宽毛玻璃 `PopUp`、顶部 `14px` 拖拽条、`34px` 行高、`16px` 图标 + `i18n::tr` 本地化文案 + 右侧 `Kbd` 快捷键徽章，按模块启用状态动态显隐并保留插件入口，支持 `↑↓`/`Enter`/`Esc` 与失焦收起。
- [x] **插件面板规范化**：Panel 模式接入 `chrome::secondary_header`，状态栏改用 `Alert::info`。

---

## P3. 次级工具窗

### 9. AI 对话（`ChatView.xaml` vs `ai_panel.rs`）

- [x] **顶栏、消息气泡与输入区对齐**：接入 `chrome::secondary_header`，用户/助手消息改用左右对齐圆角气泡（流式等待带 `Spinner`），空态改用 `Empty`，底部改为圆角 `18px` 一体化输入区（内含 `Kbd` 提示与主/危险色发送停止按钮），错误态改用 `Alert::error`。

### 10. 翻译与离线词典（`TranslateView.xaml` vs `translation_panel.rs`、`dictionary_panel.rs`）

- [x] **翻译窗对齐**：接入 `chrome::secondary_header`（内联语言切换与主/危险色翻译按钮）+ `Separator::vertical()` 双栏 + `chrome::secondary_footer`（`Kbd` 提示与字数统计）+ `Alert::error`。
- [x] **离线词典对齐**：接入 `chrome::secondary_header`，空历史改用 `Empty`。

### 11. 分词（`WordsView.xaml` vs `words_panel.rs`）

- [x] **顶栏、底栏与控件规范化**：接入 `chrome::secondary_header` 与 `chrome::secondary_footer`（`Kbd` 提示 + 选中块/字数统计），拼接模式改用 `ButtonGroup`，开关改用 `Switch`，加载/空态/错误改用 `Spinner`/`Empty`/`Alert::error`。

### 12. 便签管理器、提醒与边缘胶囊（`NotesView.xaml`、`NoteReminderView.xaml` vs `notes_panel.rs`、`app/note_reminders.rs`）

- [x] **便签管理器升级**：左侧栏拓宽至 `240px` 并补齐右边框、选中态高亮与 `Empty` 空态，底部状态/错误改用 `Alert::info`。
- [x] **便签提醒弹窗对齐**：补齐 `Timer` 图标 + 拖拽顶栏、2 行换行 SemiBold 标题、右对齐「忽略（幽灵）/ 打开（主按钮）」层级与 `Alert::error`。

### 13. 截图历史与 OCR（`ScreenshotsView.xaml` vs `screenshot_panel.rs`）

- [x] **双栏与缩略图升级**：左侧栏拓宽至 `160px` 带右边框，历史项改为带实际缩略图与尺寸标签的卡片按钮，右侧预览区补齐圆角边框容器，加载/空态/错误改用 `Spinner`/`Empty`/`Alert::error`。

### 14. 定时任务与电源提醒（`TimerView.xaml`、`PowerReminderView.xaml` vs `timer_panel.rs`）

- [x] **定时面板精修**：倒计时升级 `Hero (26px)`，取消按钮改为 `.danger()`，动作与时间模式改用 `ButtonGroup`。
- [x] **电源提醒弹窗补齐**：补齐 `Timer` 图标拖拽顶栏、实时跳动的 `34px SemiBold` 60 秒倒计时，并修正按钮主次层级（「推迟」幽灵在左、「取消定时」主强调色在右）。

### 15. 流量监控、历史与连接（`TrafficView.xaml`、`TrafficHistoryView.xaml`、`TrafficConnectionsView.xaml` vs `traffic_panel.rs`）

- [x] **实时流量、连接详情与桌面悬浮窗对齐**：
  - 主流量窗接入 `chrome::secondary_header` + 网卡监控 `Switch` + 速率旁 `56×20` 绿/琥珀同色迷你 `LineChart` + `Process traffic` 标题栏排行切换与监控 `Switch` + 进程筛选 `Input` + `Active only` `Switch` + 带表头圆角边框进程表与 `Empty` 空态；连接详情接入 `chrome::secondary_header`。
  - 桌面流量悬浮窗（`compact` 模式）改为 `124×52` 无标题栏可拖拽 HUD（`↑` 琥珀上传在上、`↓` 绿色下载在下、右键 `context_menu` 支持打开详情/关闭悬浮窗）。

---

## 暂缓项（沿用暂缓决定，暂不排期）

- [ ] 桌面卡片工作台总览（`DesktopCardsView.xaml` vs `app/desktop_cards_view.rs`、`app/card_workspace.rs`）
- [ ] 桌面便签卡片（`DesktopNoteView.xaml` vs `app/note_cards.rs`）
- [ ] 桌面截图贴图卡片（`DesktopScreenshotView.xaml` vs `app/screenshot_cards.rs`）
- [x] 桌面流量小窗（`DesktopTrafficView.xaml` vs `traffic_panel.rs` Card 模式：已对齐 `124×52` 纵排绿/琥珀紧凑 HUD 与右键菜单）
- [ ] Explorer 桌面边缘触发条

---

## 建议实施阶段

1. **阶段 1（底座统一）**：完成 P0（主题 Token、外观参数生效、统一 `56px/38px` 二级窗壳、消除手写 `Palette` 和硬编码颜色）。
2. **阶段 2（核心高频体验）**：完成 P1（重点先重构差距最大的**文件搜索三栏**、**剪贴板自适应行高**、**超级面板 AutoBox/Markdown AI 卡**、**启动器底栏与 `Kbd`/`Tag` 规范化**）。
3. **阶段 3（设置与高频辅助）**：完成 P2（**设置中心 `Sidebar` + `SettingGroup` 卡片重构与外观控件补齐**、**托盘右键 GPUI 玻璃菜单**、目录跳转与内联搜索、手势浮层与 3×3 编辑器）。
4. **阶段 4（次级工具收尾）**：完成 P3（优先修补视觉落差较大的**电源提醒倒计时/按钮层级**、**便签双栏与提醒窗**、**截图/OCR 侧栏与进度**、**流量 5 列 `DataTable`**、**AI 对话气泡与输入框**、**翻译与分词**）。

---

## 2026-12-08 UI 实机验收记录

使用最新工作区重新构建 Windows x64 Release 便携载荷（主程序 SHA-256 `BC76F084A19B13E8C3E4276CC8E8305EEAF1E6C3E27869C51D2C1168B24042E9`）。通过 Windows 非活动桌面、独立数据目录、UI Automation、定向窗口消息及 PrintWindow 截图测量客户区。原版参考当前 XAML、主题资源及仓库中的设计截图。本文前面的复选框记录代码实现进度，以下记录本轮真实画面和可复测的问题。

| 编号 | UI 验收结果 | 具体观察及证据 |
| --- | --- | --- |
| P0.1 | 部分通过，存在缺陷 | 深浅色窗口均成功绘制。设置中切换 Teal、Rounded 20、1.5x，读回配置 `#17958b`、20、1.5，强调色徽章、边框、圆角实时更新。深色主按钮存在白底白字，见下方缺陷。 [设置前后](../out/verification/Style-dark-5efc6150d42a42968d25edd23fee7783/result.json) · [浅色](../out/verification/Style-light-232c8ca90c9a4baeba6fd51741d21435/settings.png) |
| P0.2 | 部分通过 | 文件搜索、翻译、AI 对话、分词、词典、定时窗口可见统一图标标题栏及对应底栏。拖拽命中区域和流量连接/插件窗的外壳待专测。 [文件](../out/verification/Style-dark-eaaebae55b004950905e6bf2a0311d60/files-indexed.png) · [定时](../out/verification/Style-dark-070f889013924d8ea2b440ff2c1fe6de/timer.png) |
| P1.1 | 部分通过，存在缺陷 | 592 DIP 启动器深浅色通过截屏，计算器 42 结果和快捷键、搜索行下方分隔线可见。应用/命令格的长英文标签第二行发生横向裁切，待修复。附件 AI 等待/错误卡片、搜索引擎徽章和热键 Tag 组合需补测。 [计算器](../out/verification/Style-dark-857603349205455a8e3342cb73f668d0/launcher-calculator.png) · [结果裁切](../out/verification/Style-dark-857603349205455a8e3342cb73f668d0/launcher-results.png) |
| P1.2 | 部分通过 | 深浅色 372×640。六个筛选图标、来源/时间及收藏固定按钮、Alt 键帽、代码等宽文字、颜色块和图片缩略图均可见。色值和代码条目的类型标识仍显示 T。列表仍为等高行，图片最后一行在滚动视口底部截断，标签及空筛选待专测。 [深色](../out/verification/Style-dark-857603349205455a8e3342cb73f668d0/clipboard.png) · [浅色](../out/verification/Style-light-232c8ca90c9a4baeba6fd51741d21435/clipboard.png) |
| P1.3 | 待验收 | 超级面板首页、Markdown AI 结果、目录场景及独立滚动区需在可读取来源窗口和光标位置的桌面复测。 |
| P1.4 | 部分通过，存在缺陷 | 使用仅索引测试目录的 Everything，880×580 三栏成功显示文件夹与 TXT、类型 Tag、父目录、时间、大小及右侧预览。预览主操作 Open 白底白字。Everything 未运行时 Alert 错误可见。 [索引场景](../out/verification/Style-dark-eaaebae55b004950905e6bf2a0311d60/files-indexed.png) · [错误场景](../out/verification/Style-dark-857603349205455a8e3342cb73f668d0/files.png) |
| P2.5 | 部分通过 | 900×620 深浅色设置窗口、216 DIP 导航、7 个图标导航、外观卡片及 Switch 可读。外观设置实际持久化并影响画面。部分按钮只暴露 Button 角色而无 InvokePattern，定向鼠标消息操作成功。其它模块分区及超级面板设置待专测。 [深色](../out/verification/Style-dark-857603349205455a8e3342cb73f668d0/settings.png) · [设置生效](../out/verification/Style-dark-5efc6150d42a42968d25edd23fee7783/settings-after.png) |
| P2.6 | 待验收 | 真实打开/另存为对话框的目录菜单、内联搜索、扩展名 Tag 和行高/键帽未取得本轮截图。 |
| P2.7 | 已取消 | 720×560 手势编辑器深浅色成功截图，开关和默认规则列表可见。编辑单条规则及手势动作提示浮层未取到本轮画面。 [深色](../out/verification/Style-dark-870c7bca9683451f872d9a70b221b72a/gestures.png) · [浅色](../out/verification/Style-light-232c8ca90c9a4baeba6fd51741d21435/gestures.png) |
| P2.8 | 未通过 | 定向托盘右键回调取得 GPUI 菜单，实测客户区 264×320，行高 34。最后两个项目 Settings、Quit spark233 超出可视区域，UIA 仍报告它们可见。插件面板尚待截图。 [托盘截图](../out/verification/Style-dark-7f146ac301bb460581e4dc7a2b261cdc/tray.png) · [UIA 坐标](../out/verification/Style-dark-7f146ac301bb460581e4dc7a2b261cdc/tray.uia.json) |
| P3.9 | 部分通过，存在缺陷 | 780×620 AI 窗口采用独立回环服务送出 pane，得到 window 答复，左右消息气泡、一体化输入区与空态可见。发送按钮白底白字。等待和停止状态需补测。 [空态与输入](../out/verification/Style-dark-4e26193565d54f8e886b9be5bd02b044/ai-chat-input.png) · [对话](../out/verification/Style-dark-4e26193565d54f8e886b9be5bd02b044/ai-chat.png) |
| P3.10 | 部分通过，存在缺陷 | 760×460 翻译窗两栏分隔线、标题栏、字数和错误 Alert 可见。Translate 按钮白底白字。词典 655×390 浅色标题栏、查询和历史入口可见，历史及成功译文待专测。 [翻译](../out/verification/Style-dark-870c7bca9683451f872d9a70b221b72a/translation.png) · [词典](../out/verification/Style-light-bff169297b4d43aca7d15920817fb30c/dictionary.png) |
| P3.11 | 部分通过 | 610×380 分词窗口实际从独立剪贴板夹具打开，词块、拼接 ButtonGroup、两个 Switch 与底部统计可见。选中态及加载、空态、错误未覆盖。 [截图](../out/verification/Style-dark-5efc6150d42a42968d25edd23fee7783/words.png) |
| P3.12 | 部分通过 | 840×580 便签管理器深浅色双栏及空态可见，尚未使用带内容/提醒的便签验收选中态和提醒弹窗。 [深色](../out/verification/Style-dark-857603349205455a8e3342cb73f668d0/notes.png) · [浅色](../out/verification/Style-light-232c8ca90c9a4baeba6fd51741d21435/notes.png) |
| P3.13 | 部分通过 | 620×430 截图历史浅色双栏、预览空态和顶栏图标可见。真实截图项、OCR 结果和加载状态待补测。 [截图](../out/verification/Style-light-232c8ca90c9a4baeba6fd51741d21435/screenshots.png) |
| P3.14 | 部分通过 | 420×400 定时窗口的共用顶栏、动作/时间 ButtonGroup、输入及底栏可见。倒计时、取消按钮、提醒弹窗待安全夹具验收。 [截图](../out/verification/Style-dark-070f889013924d8ea2b440ff2c1fe6de/timer.png) |
| P3.15 | 部分通过 | 608×464 流量窗口打开，实时/历史标签和采样状态可见。隔离桌面截屏时没有速率和进程数据，历史、连接详情还需数据夹具复测。 [截图](../out/verification/Style-dark-4ca5df216a294737ad096c54e5e31c2c/traffic.png) |

### 实测缺陷待办

- [x] P0 / P1.4 / P3.9 / P3.10：深色主题主操作按钮白底白字。已在 [window_host.rs](../src/Pane.Rust/src/app/window_host.rs) 补齐 `theme.tokens = ThemeTokens::from(theme.colors)` 同步（待第二轮截屏复测 Open / Send / Translate）。
- [x] P1.1：启动器应用/命令长标签第二行横向裁切。已在 [launcher_layout.rs](../src/Pane.Rust/src/ui/launcher_layout.rs) 磁贴文本补齐 `min_w_0().overflow_hidden().text_ellipsis()` 与紧凑左右内边距（待第二轮截屏复测）。
- [x] P1.2：代码和颜色条目专用类型图标仍显示 T。已在 [clipboard_panel.rs](../src/Pane.Rust/src/clipboard_panel.rs) 分别映射为 `IconName::Code` 与 `IconName::Droplet`（待第二轮截屏复测）。
- [x] P2.8：托盘菜单动态高度未覆盖所有条目导致 Settings 和 Quit spark233 被裁切。已新增 `platform::place_popup_near_mouse` 通过 `SetWindowPos` 同步设置完整窗口高度并避让任务栏（[platform.rs](../src/Pane.Rust/src/platform.rs)、[tray_menu.rs](../src/Pane.Rust/src/app/tray_menu.rs)，待第二轮截屏与 UIA 坐标复测）。
- [x] P2.5：部分外观控件缺少 UIA InvokePattern。已移除 [settings_view.rs](../src/Pane.Rust/src/app/settings_view.rs) 外观按钮上的 `.selected(...)` / `ButtonGroup` 包装，改用 `.primary()` / `.ghost()` 保留标准按钮 `InvokePattern`（待第二轮 UIA 复测）。

完整验收入口为 `out/verification/check-style-windows.ps1`，各结果目录保留截图、UIA 树和实际窗口客户区尺寸。组合探针在连续调用词典或流量前曾超时，拆分为独立用例后两个窗口都成功取得截图。桌面卡片的五项仍按文档暂缓。

### 第二轮 UI 复测

便携包主程序 SHA-256 为 `4F1C5240E65082763DFC1FC42A7526F40663CDA8989404CE041D5FF9CA02B572`，49 个文件均匹配清单。验证使用 Windows 非活动桌面的深色窗口、独立数据和 UI Automation。

| 缺陷 | 复测结果 | 证据 |
| --- | --- | --- |
| 深色主按钮白底白字 | 通过。文件搜索 Open、AI 对话 Send、翻译 Translate 均为蓝底，文字可见。 | [文件搜索](../out/verification/Style-dark-85542a93c1424e1cb296917a9b281475/files-indexed.png) · [AI 对话](../out/verification/Style-dark-6f8c2df506ff4485bcb3a92a54cba583/ai-chat-input.png) · [翻译](../out/verification/Style-dark-6f8c2df506ff4485bcb3a92a54cba583/translation.png) |
| 启动器长标签裁切 | 通过。搜索 `Settings` 时三条长命令标签的第二行均在磁贴边界内显示省略号。 | [启动器](../out/verification/Style-dark-86b1cb9eeb3e487c8bdf6afd666b2ca1/launcher-results.png) |
| 剪贴板代码与颜色类型图标 | 通过。代码夹具显示括号形代码图标，十六进制色值显示水滴图标和色块。 | [剪贴板](../out/verification/Style-dark-86b1cb9eeb3e487c8bdf6afd666b2ca1/clipboard.png) |
| 托盘菜单底部裁切 | 未通过。两轮定向托盘回调后客户区均为 264×320 DIP，Settings 仅露出上边缘，Quit spark233 完全不可见。隔离桌面的 `GetCursorPos` 返回 5，系统仍能从该点读到 1920×1032 工作区。主交互桌面的实际托盘右键显示待核对。 | [截图](../out/verification/Style-dark-3682cab2b57647d89e2897c58c2808f5/tray.png) · [控件坐标](../out/verification/Style-dark-3682cab2b57647d89e2897c58c2808f5/tray.uia.json) · [窗口尺寸和监视器探针](../out/verification/Style-dark-3682cab2b57647d89e2897c58c2808f5/result.json) |
| 外观控件 UIA InvokePattern | 复跑通过。4 个色板、2 个圆角和 3 个动效速度按钮均以 InvokePattern 调用并逐项读回落盘值。单独一轮首次调用 Moss 时未读到保存结果，下一轮完整通过。 | [逐项读回](../out/verification/Style-dark-aaa13c7eef404b139aeed4d0900f6ae1/result.json) · [首次调用记录](../out/verification/Style-dark-6a17613539084645ac447b65c218f7a8/result.json) |

### 托盘菜单裁切修复复测

GPUI 首次激活会恢复窗口创建时的尺寸。托盘菜单复用原生弹窗激活，并按 Win32 客户区计算菜单尺寸。隔离桌面以定向托盘回调打开新版，深浅色客户区均为 264×394 DIP，Settings 和 Quit spark233 完整显示。浅色用例通过后台操作打开设置，重新打开菜单后退出测试实例。 [深色截图](../out/verification/Style-dark-14eb52eeb6294175879cf8758f7c8983/tray.png) · [浅色截图](../out/verification/Style-light-07b8162296984f6a9e8cbf7c3f8c75d7/tray.png) · [交互结果](../out/verification/Style-light-07b8162296984f6a9e8cbf7c3f8c75d7/result.json)
