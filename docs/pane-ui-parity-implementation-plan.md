# spark233 原版 Pane 复刻实施与验收清单

## 范围和基准

以本机 Pane 提交 `583e371` 为源码基准。验收用用户日常使用的原版 Pane，同一台机器和同一组数据逐项对照。如果安装版与源码基准不同，在相关条目记录版本和实际行为。spark233 以 `bd3c72b` 及当前启动器工作区实现为起点，界面继续使用 Rust + GPUI Kit。桌面卡片、卡片总览与桌面工作台沿用暂缓决定。 [原版源码](https://github.com/bhwa233/Pane/tree/583e371b1ddab05f0b9a8ca83c6222b14799ca04) · [现有功能和验收记录](pane-rust-todo.md)

每个面板都覆盖布局与字体、数据与操作、全局和面板内快捷键、鼠标动作，以及窗口唤出、拖动、关闭和焦点。以原版源码中的条件和顺序为准，包括同一快捷键在普通结果、菜单、编辑框和对话框中的不同动作。保留 spark233 的插件、设置、数据模型和既有联动。启动器上一次的后台验证只证明了部分路径，下面仍列出待复刻或待实测的行为。

## 共用界面和窗口宿主

| 项目 | 对照标准 |
| --- | --- |
| 外观 | 从原版主题和对应 XAML 取窗口宽高、间距、行高、字号、字重、图标和颜色，覆盖浅色、深色和随系统切换。普通 UI、展示、等宽、公式分别复制对应字体及回退顺序。普通 UI 依次为 MiSans VF、Microsoft YaHei UI、Segoe UI Variable Text。 |
| 控件 | 复用 Kit 的输入、列表、按钮和菜单，逐项对照选中、悬停、禁用、占位、空结果、错误提示和加载状态。支持简中、繁中、英文及混排，核对实际折行、截断和光标。 |
| 位置与拖动 | 对照不同面板的默认锚点和唤出来源。只有原版允许拖动的区域可以移动。输入框、文字选择、滚动条、可拖出图片或文件、按钮和菜单保持本身的鼠标行为。核对开始拖动阈值、鼠标捕获、跨屏、边界、DPI 及拖完释放。按面板核对位置记忆、重开和双击复位。 |
| 显示与关闭 | 核对激活与被动显示、同一热键再次按下、动画中重开、Esc 的分层顺序、鼠标外点、失焦、托盘切换、子窗口和原生文件对话框。原版保持打开的场景也要实测。关闭后按原版恢复前台及目标输入控件。 |
| 玻璃与动效 | 对照原版亮度、饱和度、高光、阴影、额外模糊、圆角和入退场节奏。spark233 当前为 DWM 背景。先在启动器验证 Windows Composition 与 GPUI 内容叠加，将同壁纸、同主题的实际差异列入评审。 |
| 无障碍与输入法 | 核对 Tab 顺序、键盘可达性、选中态、角色名称、可调用动作和状态播报。被动面板检查第一键和 IME 组合输入，排除丢字、重复输入及关闭后键盘仍被面板接管。 |

[原版主题](https://github.com/bhwa233/Pane/blob/583e371b1ddab05f0b9a8ca83c6222b14799ca04/src/Pane.App/Themes/Tokens.xaml) · [原版位置与拖动](https://github.com/bhwa233/Pane/blob/583e371b1ddab05f0b9a8ca83c6222b14799ca04/src/Pane.App/Hosting/PanelPosition.cs) · [spark233 窗口宿主](../src/Pane.Rust/src/app/window_host.rs)

## 全局快捷键与注册规则

| 入口 | 原版基准 | spark233 对照 |
| --- | --- | --- |
| 启动器 | 默认 `Alt+Space`。支持自定义及左右修饰键双击。已显示且在前台时再按收起。 | 默认键已对齐。双击绑定的录入、保存、启动和分派通过后台复测。物理按键和重开条件继续实测。 |
| 剪贴板 | 默认 `Alt+V`。支持双击、自定义和可选接管 `Win+V`。开启接管时可选择是否保留单独热键。 | 默认键已对齐。双击绑定保存后可唤起和收起。被动路由、物理输入、接管失败及退出恢复继续验证。 |
| 截图与截图历史 | `Alt+A` 截图，`Ctrl+Alt+A` 打开历史。两条路径独立。 | 已有两个独立的全局绑定及设置项，截图模块启停时一起注册或释放。默认键、定制键及与其他模块的冲突待实测。 |
| 超级面板 | `Ctrl+Alt+S` 或长按鼠标后退侧键，支持在设置中调整。 | 默认键相同。核对侧键阈值、短按原动作、选区上下文、重复唤出和前台归属。 |
| 文件对话框跳转 | `Ctrl+G` 直接跳转，`Ctrl+Shift+G` 弹出目录菜单。 | 核对在支持的打开／另存为窗口中注册，退出对话框及时解除并检查绑定冲突。 |
| 手势暂停 | 已移除。 | 2026-12-08 取消验收。 |
| 笔记、分词和应用专属热键 | 便签默认 `Ctrl+Alt+N`，分词出厂未绑定，可在设置中录入。应用专属键以用户配置为准。 | 新配置的便签默认值已对齐。分词默认未绑定，可在设置中录入或清空。已有配置里的快捷键继续读取。 |

用一份全新设置和一份已有用户绑定的测试设置分别验证。覆盖应用自己的冲突、被第三方占用、切换 Esc 后取消、保存重启、模块停用与重启、安装卸载恢复以及实际唤出动作。底栏、菜单、工具提示和设置页以有效绑定显示。桌面卡片热键随卡片暂缓。 [原版 Shell 热键](https://github.com/bhwa233/Pane/blob/583e371b1ddab05f0b9a8ca83c6222b14799ca04/src/Pane.App/Hosting/ShellHotkeyBindings.cs) · [spark233 热键设置](../src/Pane.Rust/src/settings.rs)

## 启动器、剪贴板和超级面板

### 启动器

| 场景 | 原版对照要求 |
| --- | --- |
| 首页和结果 | 默认宽 592，搜索行高 60，底栏高 34。紧凑、标准、宽版分别 510／592／756，网格 6／7／9 列。核对已固定、最近使用、空首页、算式、最佳项、应用和动作网格、文件列表和查看全部。新版已有分组网格、搜索行和快捷链接表单，尺寸选项、行数规则和结果优先级继续逐项对照。 |
| 查询和附件 | 核对网站关键字、搜索历史、终端命令、别名、学习排序、应用目录、文件查询。输入保留和自动附件时段设置已接入，默认清空和 3 秒内自动附带。定向热键复测了默认清空、近期图片到期、保留一分钟和关闭自动附带。实体键盘与实时剪贴板事件继续验收。 |
| 定位与关闭 | 原版默认在指针所在显示器的工作区偏上居中，可拖搜索行空白处到其他显示器并记住显示器及逻辑坐标，双击同一区域复位。窗口随结果展开，输入和按钮可正常交互。新版已用定向消息验证拖动保存、重启恢复、双击复位和前台焦点归还。输入桌面已复测失焦设置的开关与剪贴板覆盖例外。实体拖动、跨屏和混合 DPI 仍需对照。 |
| 结果快捷键 | 上下选择相邻视觉行最接近的一项，到顶底即止，左右在当前网格行内回绕，启用光标优先时核对同键的输入行为。Enter 执行，`Ctrl+Enter` 对相应项打开所在位置，`Ctrl+Shift+Enter` 提权执行应用或终端。`Ctrl+K` 或右键打开项菜单，菜单内上下、Enter 和数字键操作，Esc／`Ctrl+K` 返回。 |
| 情境快捷键 | 按住 Alt 显示动作序号，`Alt+1…9` 触发对应动作。Tab 按选中项进入文件窗口、填入网页或命令、继续翻译或对话。空输入 Backspace 移除附件，`Shift+Delete` 删选中的网页搜索历史。对照当前预览的固定 Tab 路由、`Ctrl+P` 和 Alt 动作。 |
| 编辑与 AI | Esc 先退出快捷链接表单、别名、项菜单或 AI 卡片。普通状态下依次清查询、去附件、收起。参数表单核对未填校验、焦点、确认打开与取消。内嵌 AI 卡片核对 Enter、`Ctrl+C`、`Ctrl+R`、Tab、Esc、方向与翻页键在对应状态的动作。 |

[原版启动器](https://github.com/bhwa233/Pane/blob/583e371b1ddab05f0b9a8ca83c6222b14799ca04/src/Pane.App/Views/LauncherView.xaml.cs) · [spark233 启动器](../src/Pane.Rust/src/ui.rs)

### 剪贴板

| 场景 | 原版对照要求 |
| --- | --- |
| 布局与筛选 | 372 × 640 逻辑像素，靠近指针显示。顶栏搜索框 32 高，下面是全部、收藏、文字、图片、文件、已固定六个分类图标及独立收藏夹入口。列表按已固定、今天、较早分组，行内保留来源、类型、图片缩略图和收藏／固定，底栏显示实际可用键。当前 Rust 版已采用 372 × 640，搜索、分类和分组已接入，指针定位与实际交互继续验收。 |
| 搜索与分组 | 对照每次唤出重置的查询、分类和展开状态，刷新时保留当前选择。查询覆盖文本、文件名、来源和备注，文字分类包括代码、链接和颜色。空查询的非固定视图折叠超过 3 条的固定项，覆盖展开、折回、分页和空列表。普通历史与归档收藏按原版可见规则处理。 |
| 剪贴板内容与动作 | 覆盖文字、代码、链接、颜色、图片和文件，复制来源、固定、收藏、备注、标签、命名收藏夹、导入图库、移除与永久删除。右键按类型展示粘贴、纯文本粘贴、转交、分词、导出等动作，悬停选中、单击条目粘贴。行内按钮保持独立点击。回归已有草稿、合并、OCR、排除程序及传给 AI、翻译、启动器。 |
| 键盘 | 上下选中，Enter 原格式粘贴，`Shift+Enter` 纯文本，文件为路径，图片沿原版对应行为。`Alt+1…9` 粘贴时间线条目，固定筛选按该列表编号。`Ctrl+P` 切换固定，Tab 按设置把兼容条目附给启动器。Esc 依次清查询、退出收藏夹、收起。在启动器内选择时 Enter 填入、Esc 返回，收藏夹入口按该模式显示。 |
| 被动显示与窗口 | 默认保留原应用焦点，导航／粘贴在被动状态可用。点击或输入搜索后接管编辑，首键和中文 IME 正常。搜索行空白可拖动，输入框、行按钮和文字各自处理点击和选中。核对点击外面、前台切换、原生文件选择器例外、关闭后的焦点和真实粘贴目标。 |

[原版剪贴板](https://github.com/bhwa233/Pane/blob/583e371b1ddab05f0b9a8ca83c6222b14799ca04/src/Pane.App/Views/ClipboardView.xaml.cs) · [原版被动键盘](https://github.com/bhwa233/Pane/blob/583e371b1ddab05f0b9a8ca83c6222b14799ca04/src/Pane.App/App.ClipboardFocus.cs) · [spark233 剪贴板](../src/Pane.Rust/src/clipboard_panel.rs)

### 超级面板

| 场景 | 原版对照要求 |
| --- | --- |
| 场景与位置 | 热键和侧键都在指针附近唤出。按文件选区、文件对话框、文字选区、主页的优先级对照。原版宽 360、内边距 12、高度随内容。拖选区头部移动，动作按钮和选区文字保持可操作。当前 Rust 版已采用 360 宽的可变高度布局，触发位置和对话框场景继续验收。 |
| 主页与文件对话框 | 主页常用应用按 4 × 2 网格显示，格子宽 84 DIP、高 76 DIP，图标为 36 DIP。无常用应用时显示提示及「添加」按钮，按钮打开超级面板设置。工具条覆盖剪贴板、新建桌面便签、文件搜索和启动器。方向键按网格导航，Enter 执行，数字 1–8 对应常用应用。文件对话框按打开目录和最近目录分组，沿用「显示最近目录」开关和原版前 8 行，方向键、Enter、数字 1–8 和鼠标选取跳转。桌面卡片暂缓期间记录新建便签的具体交付形态。 |
| 文字、文件、图片 | 文字引用、文件图标和名称摘要、单图选区、自动翻译和结果卡片按原版状态呈现。覆盖直接打开可识别目标、复制、网页搜索、翻译、AI 预设、资料转交、文件路径和名称、插件动作。继续支持现有 OCR、词典或扩展入口。 |
| 选区快捷键 | 选区模式左右选动作，1–6 触发可用动作，Enter 执行选中项或在可替换时回填结果，`Ctrl+C` 复制结果卡片，`Ctrl+R` 重试，Tab 继续符合条件的翻译，Esc 关闭。操作前核验原始选区和目标控件。 |
| 窗口及触发 | 原版默认长按后退侧键 400 ms，可改中键／侧键，短按保留原行为。核对排除应用、全屏退让、前台变更导致旧结果丢弃、被动键盘路由、主动方式及关闭后恢复来源。保留既有插件权限与选区撤销处理。 |

[原版超级面板](https://github.com/bhwa233/Pane/blob/583e371b1ddab05f0b9a8ca83c6222b14799ca04/src/Pane.App/Views/SuperView.xaml.cs) · [原版场景](https://github.com/bhwa233/Pane/blob/583e371b1ddab05f0b9a8ca83c6222b14799ca04/src/Pane.App/Views/SuperView.Scenes.cs) · [spark233 超级面板](../src/Pane.Rust/src/super_panel.rs)

## 其余面板与功能

| 面板或能力 | 界面、操作与窗口验收 |
| --- | --- |
| 文件搜索 | 常规窗口 880 × 580，最小 640 × 420。核对查询、分类、筛选、排序、结果扩展、预览、空状态和 Everything 不可用提示。上下选中、PageUp／PageDown 翻页、Enter 打开、`Ctrl+Enter` 定位、Tab／`Shift+Tab` 循环可用分类、Esc 先清后关、`Ctrl+W` 关闭。鼠标单击选中、双击打开、拖出文件。打开和保存对话框分别验收 Enter 修饰键及原窗口回焦。 |
| 对话框查找和目录跳转 | 按原版 560 宽的对话框搜索条、相对打开／另存为窗口的位置，以及上下空间调整。Esc 先清查询再折叠，展开时方向键选中、Enter 按修饰键写入或跳转、Tab 打开扩展文件结果。目录菜单约 340 宽，带拖动区，核对上下回绕、Enter、主键区和小键盘 1–9、Esc、菜单关闭、自动跳转、同路径重开和旧窗口释放。 |
| 截图与 OCR | 截图历史 620 × 430，最小 480 × 320。核对首次显示器位置、会话内恢复窗口大小和位置、失焦解除临时置顶及 `Ctrl+W` 关闭。验证截图和历史两个全局入口，区域选择、确认／取消、标注、编辑保存 `Ctrl+S`、二维码和滚动截图、历史筛选以及原图和结果归档。OCR 验证文本与原图点选、拖选及 Shift 扩展选区、复制、缩放和键盘焦点。截图选择层核对方向键微移、Enter 确认和 Esc 取消，长截图单独核对复制及保存。截图遮罩、多屏和真实拖选单独实测。图钉与卡片联动按卡片范围暂缓。 |
| 便签 | 管理器 840 × 580，最小 600 × 360。核对侧栏、分类、编辑区、空状态、搜索、回收站、导入导出、自动保存、版本记录／恢复和提醒。`Ctrl+N` 新建，`Ctrl+S` 保存，`Ctrl+W` 关闭。验证多窗口焦点和各入口跳到同一便签。桌面便签卡片相关界面暂缓。 |
| 翻译 | 760 × 460，最小 560 × 340。核对语言、源文本和结果布局、语言交换、固定、复制、历史和清理。`Ctrl+Enter` 主动翻译，Esc 优先关闭历史并归还焦点，否则清理源文本并保持窗口，`Ctrl+W` 关闭。对照启动器、剪贴板、超级面板转入携带的文本和状态。 |
| AI 对话 | 780 × 620，最小 520 × 420。核对会话侧栏、模型、消息、公式、复制、流式开始／停止／重试、错误和预设。输入框 Enter 发送，`Shift+Enter` 换行。Esc 依次按模型菜单、生成中、普通输入状态处理。`Ctrl+N` 新会话，`Ctrl+W` 关闭。在线鉴权和结果按现有测试条件记录。 |
| 分词及离线词典 | 分词对照词块、标点开关、连续拖选、历史来源和输出连接方式。左右或上下移动，Shift 扩展选区，Space 选中或取消，`Ctrl+A` 全选，Enter／`Ctrl+C` 复制，条件满足时 Tab 送出，Esc 先清选区再关闭，`Ctrl+W` 关闭。对照 Smart／空格／换行三种拼接方式及顶部拖动区。离线词典保留 spark233 已实现的导入、查询、历史、结果复制与数据校验，并用共有控件样式验收。 |
| 网络流量 | 核对主视图、连接和历史窗口。连接 550 × 370，最小 380 × 290，`Ctrl+W` 关闭。历史 608 × 464，最小 500 × 320，检查过滤、应用关键字、分页、当前速率和累计值。覆盖总网速、进程排行、连接与历史跳转，以及助手的状态和安装入口。真实签名及服务操作按已约定的测试范围记录。 |
| 定时与提醒 | 定时窗口 420 × 400，核对输入、预设、任务状态、倒计时、提醒、修改和取消。原版 Enter 在按钮可用时启动，`Ctrl+W` 收起窗口，Esc 保持窗口打开。分别核对关闭窗口、取消计时和失焦时的状态。测试使用可取消的计时任务。 |
| 鼠标手势 | 2026-12-08 用户取消此功能，相关验收项已移除。 |
| 设置、托盘和共享窗口 | 核对模块和设置层级、热键录入、冲突提示、即时外观、恢复默认、语言、窗口标题区拖动、缩放、最小化、关闭和重开。设置原版首选 900 × 620。原版托盘宽 264，核对 14 高拖动区、当前热键提示、方向键、Enter、Esc、模块条目、启停与退出。独立窗口的 Esc 行为按各自模式复刻。 |
| 插件、同步、数据与交付 | 回归启动器结果和菜单、超级面板动作、专用面板及设置页，覆盖禁用和撤权、错误、取消和卸载。回归本地备份恢复、同步设置、热键和布局保存、退出清理、安装与卸载。现有 Windows 实机与线上验收条件继续按 TODO 逐项记录。 |

[原版文件窗口](https://github.com/bhwa233/Pane/blob/583e371b1ddab05f0b9a8ca83c6222b14799ca04/src/Pane.App/Views/FilesView.xaml.cs) · [原版二级窗口宿主](https://github.com/bhwa233/Pane/blob/583e371b1ddab05f0b9a8ca83c6222b14799ca04/src/Pane.App/App.Secondary.cs) · [现有模块验收清单](pane-rust-todo.md)

## 实施顺序和并行分工

1. **窗口、热键与启动器回归**。先对齐 Windows 定位、拖动命中、焦点与窗口关闭，以及全局绑定的注册和保存行为。在已有启动器上验收分层 Esc、菜单、默认热键、拖动重开和焦点。
2. **剪贴板**。用固定、收藏、图片和文件夹具验收筛选、时间分组、键盘与菜单，再接入被动输入、指针定位、真实贴回和启动器叠层。
3. **超级面板**。覆盖主页、对话框、文字、文件及图片场景，恢复两种唤出方式的定位、选区头部拖动、有效快捷键和关闭条件。
4. **其余面板**。文件搜索与目录跳转一起验收，截图与 OCR 一起验收。便签、翻译、AI、分词、词典、网络流量、定时、手势、托盘及设置按各自清单推进。
5. **整体验收**。复测跨模块转交、主题、键盘冲突及关闭顺序。用同一版本便携包重复开启和退出。

剪贴板、超级面板与其他模块可以并行核对或实现各自视图。窗口宿主、系统热键和共享主题的改动集中合并，并先验证共享行为再接各面板。

## 验收交付

- 以同一数据、语言、主题、缩放和壁纸对照关键状态。每个面板记录原版预期、spark233 结果、通过项、差异和待测项。
- 优先用后台 UI Automation 验证控件角色、焦点顺序、状态提示和按键触发。真实拖窗、跨屏或混合 DPI、物理侧键、输入法、前台焦点和实际剪贴板粘贴用副屏单独验证。原版与新版分别核对点击、拖动、关闭、重开和位置记忆。
- 夹具包括空与非空首页、相同查询和附件、超过折叠条数的固定记录、跨时间的剪贴板历史、文字和文件选区，以及打开／保存对话框。对比原版在同一键位、同一焦点与同一模式下的响应。
- 每批交付可本地运行的 Windows x64 便携包，附构建、回归和对照记录。按项记录源码确认和实际验证结果，实机未覆盖的条目保持待验状态。

## 2026-12-06 收尾记录

- 已写入本地工作区。启动器加了分层 Esc、空查询 Backspace 移除附件及方向键边界。截图历史增加可单独设置的 Ctrl+Alt+A。剪贴板接入独立搜索、分类、时间分组和固定项折叠，旧记录缺少复制时间时归入较早。超级面板接入 360 DIP 自适应布局、选区头部拖动区和 GPUI 焦点内键盘操作。
- 本轮格式检查、严格 Clippy、Release 构建和本地便携打包均通过。第一次后台启动器测试未找到输入框，原因待查。更新后的便携包待重跑后台验收。 [构建日志](../out/verification/parity-round2-build.log) · [后台启动错误](../out/pane-parity-round2/initial-launcher-error.txt)
- 接续用最新便携包和独立测试数据运行启动器分层 Esc 和剪贴板筛选、分组测试。分别验证默认热键和隔离测试绑定，避免把热键注册问题和启动器界面问题混在一起。随后补剪贴板和超级面板的被动按键、焦点归还，以及实际拖动和位置恢复。

## 2026-12-07 验收记录

- 启动器复用超级面板的目标识别逻辑，在后台解析文本附件里的网址与本地路径，显示「直接打开」结果和文件的资源管理器入口。非活动桌面通过 UI Automation 验证两种目标及移除附件，实际启动目标继续验收。 [本地路径](../out/verification/LauncherTextTarget-3e384460a2d64e8abeed45597688beae/result.json) · [网址](../out/verification/LauncherTextTarget-c0c65e910b0543c0bc0b633a49554388/result.json)

- 文件附件显示原版的打开、所在文件夹与复制路径三项，并支持按标题筛选。后台 UI Automation 验证了三行及筛选，通过「打开」执行两个独立夹具并核对完整路径。资源管理器选中与剪贴板内容读回待验。 [文件附件复测](../out/verification/LauncherFileActions-9d990edc075840e79f6aac879d516e30/result.json)

- 启动器显示剪贴板图片的尺寸及「另存为」「复制图片」两项，查询按动作标题筛选。隔离桌面从剪贴板转交图片后，通过 UI Automation 和定向 Win32 消息完成原生另存为，导出的 PNG 与历史原图哈希一致。系统剪贴板写入待在独立会话读回验证。 [图片附件复测](../out/verification/LauncherImage-5c2047105f3f4040a2e76d07f160ef7b/result.json)

- 启动器失焦开关和剪贴板覆盖选入接入 Windows 前台切换。UI Automation 确认覆盖时收藏夹入口收起、底栏读到选入和返回提示。使用定向 Esc 和 Enter 确认焦点归还、原查询保留、短文本填入、多行文字和文件成为附件。关闭失焦收起时，切换到外部窗口后启动器保留。非活动桌面复测独立剪贴板分组、固定筛选与搜索通过。 [失焦收起开启](../out/verification/LauncherClipboard-9b9a78b9bbfd40a4ae2dc66bd3bb2a33/result.json) · [失焦收起关闭](../out/verification/LauncherClipboard-fb41ac5e1b1c42bab779c27b8f591c58/result.json) · [独立剪贴板](../out/verification/Spark233Todo-6726ed22c70749f5865355ad488a223c/result.json)

- 启动器按原版工作区位置唤出，以搜索行的 60 DIP 高度计算纵向位置。拖动保存显示器与逻辑坐标，结果区伸缩沿同一位置按工作区边界排布。单屏独立桌面在 1920 × 1032 像素工作区验证默认客户区原点为 (664, 243)，定向移到 (160, 120) 后查询展开与进程重启均保留位置，定向双击复位。输入桌面验证热键唤出、搜索焦点和关闭后焦点归还。 [保存复测](../out/verification/LauncherPosition-6da34586de9545ccb6a3783601b9ad77/result.json) · [重启与复位](../out/verification/LauncherPosition-4fc871e4f3a74128a07ab2e885972345/result.json) · [输入桌面焦点](../out/verification/LauncherForeground-1c84222884054d11b5854d70b5734cce/result.json)

- 剪贴板和超级面板接管同一个原生键盘路由，切换后忽略旧窗口或旧唤出的通知。输入桌面上的定向消息验证剪贴板被动显示、切换面板、选择与固定、搜索接管、WM_CLOSE 归还焦点和复用窗口重开。测试 Windows 会话只有一台 1920 × 1080、100% 缩放的显示器。实体键盘首字符重放、中文 IME、物理点击、实际贴回和多屏待验。 [输入桌面](../out/verification/ClipboardFocus-c557fce20ad44c28b1edf922f16af069/result.json) · [非活动桌面](../out/verification/Spark233Todo-5038dc2f759f44b6a802d7294ab078c8/result.json)

- 用稳定的 `launcher-query` 自动化 ID 找到启动器输入框。非活动桌面验证输入 `6 * 7` 后首个 Esc 清空查询且窗口保持可见。附件、菜单与最终关闭的完整 Esc 顺序待验收。
- 从启动器打开剪贴板，用三条独立记录核对已固定、今天、较早的结果顺序。固定筛选只保留固定项，切回全部后搜索只保留命中项。Windows UI Automation 可读到条目和筛选按钮，当前未读到「Today」及「Earlier」分组标题。
- 分词默认未绑定，可在设置中录入或清空。带旧格式绑定的配置可读回并注册，清空后两种配置均保存未绑定状态并释放按键。截图及截图历史的独立测试绑定也已核对注册。
- 超级面板的旧后台探针未打开窗口。同一非活动桌面实测 `GetCursorPos` 返回错误 5，当前键盘唤出路径需要该调用成功。指针位置、鼠标侧键及前台焦点继续在真实输入桌面验收。
- 当前 Windows 输入桌面通过定向热键消息和 UI Automation 复测超级面板。指针位置读取成功，客户区宽 360 DIP，设置与关闭按钮可读，直接调用关闭可收起，原窗口可复用，再次触发热键可收起。复测对前台窗口采样 230 次，其中 2 次归属测试进程，因此被动显示与焦点归还仍待验收。物理侧键、选区贴回和剪贴板回退路径未覆盖。 [验收结果](../out/verification/SuperInputDesktop-d91c6ea635d541e999a3126c52e404db/result.json)
- 剪贴板分组增加标题无障碍语义及简繁体文案。分词补齐 Ctrl+A、Enter、Ctrl+C、Ctrl+W 和分层 Esc 的面板内快捷键。Release 构建和严格 Clippy 通过，重建便携包后在非活动桌面读到 Today、Earlier 标题，并验证从剪贴板打开分词、选中全部、第一次 Esc 清选区、第二次 Esc 关闭窗口。其余分词快捷键和方向键仍待验收。 [验收结果](../out/verification/Spark233Todo-a2fdffb78c14431ca67ece4d85efd71c/result.json)
- 当前 Windows 会话仅枚举到一台 1920 × 1080 显示器，多显示器及混合 DPI 的实机验收待多屏环境。
- 分词进一步接入方向键、Space、Shift 连选、Shift 点击和 Tab 转交启动器，方向键使用实际词块布局及滚动位置。严格 Clippy、Release 构建及便携打包通过。非活动桌面验证 Space、Right、Space 选中相邻两个词块，再全选并分两次 Esc 清选区和关闭窗口。上下跨行、Shift 连选及 Tab 转交尚待实机复测。 [验收结果](../out/verification/Spark233Todo-0290882a35c9478f8d2c4e75ed2df71a/result.json)
- 翻译面板按原版接入 Ctrl+Enter、Ctrl+W、分层 Esc 和最小窗口尺寸 560 × 340。用启动器 `tr` 前缀及 Tab 打开，验证 Esc 先退出历史并保留源文本，再按 Esc 清空源文本且保持窗口。分词拼接方式切换也接入宿主设置，非活动桌面点击 Line 后核对已保存配置。严格 Clippy、Release 构建和便携打包通过。实际 Ctrl+Enter 与 Ctrl+W 待复测。 [翻译验收](../out/verification/Spark233Todo-955337942d644bbe965acb869ee439e6/result.json) · [分词验收](../out/verification/Spark233Todo-41b6118a9126461984f739e478dd32e8/result.json)
- AI 对话窗口默认 780 × 620，最小 520 × 420，接入 Enter 发送、Shift+Enter 换行、Esc 停止生成或清空草稿、Ctrl+N 新会话和 Ctrl+W 关闭。严格 Clippy、Release 构建及便携打包通过。非活动桌面通过启动器 ai 前缀及 Tab 转入测试文本，核对第一次 Esc 清空输入并保留窗口，UI Automation 读到 New chat 按钮。发送、生成中停止和组合键尚待针对性复测。 [验收结果](../out/verification/Spark233Todo-b15c789bffa74b6eaa545cf686850935/result.json)
- 文件搜索对齐默认 880 × 580、最小 640 × 420 及 50 DIP 结果行。支持 Tab／Shift+Tab 切换分类、方向键和 PageUp／PageDown 移动选区、两级 Esc、Ctrl+W 和 Ctrl+Enter 在 Explorer 定位。仅选文件夹的对话框限定为文件夹分类。严格 Clippy、Release 构建和便携打包通过。非活动桌面通过 UI Automation 确认启动器查询传入、Tab 依次选中文件夹和文档、两次 Esc 分别清空查询和关闭窗口。真实 Everything 索引中的选区移动、反向切换、Explorer 定位和目录跳转仍待实测。 [验收结果](../out/verification/Spark233Todo-a2dd6ea1c6864e77942de3336a629cc5/result.json)
- 用本次 Rust 主程序、原生探针 DLL 和独立 Everything 索引回归内联对话框查找。文本筛选保留两个文本结果和文件夹，排除 PNG。限定扩展名后通过 Down 和 Enter 选择并提交第二个文本结果，原生文件对话框读回完整路径。 [验收结果](../../Pane/out/Spark233Checka6df551ed33e4643b9a4bdc2cc33ac62/result.json)
- 便签管理器采用原版默认尺寸 840 × 580 和最小尺寸 600 × 360。非活动桌面通过 UI Automation 填写标题并投递定向按键，验证 Ctrl+S 保存、Ctrl+N 打开空白编辑器、Ctrl+W 关闭并保留尚未保存的标题。通过 SQLite 核对写入结果。 [便签验收](../out/verification/Spark233Todo-8931cbf51a284187b19303c9b3f44abd/result.json)
- 截图历史采用原版默认尺寸 620 × 430 和最小尺寸 480 × 320，首次创建以指针所在显示器的工作区定位。非活动桌面从启动器打开历史，通过 UI Automation 核对新截图入口，投递 Ctrl+W 后确认窗口关闭。严格 Clippy、Release 构建和便携打包通过。多屏首次落点、拖动后重开和临时置顶解除仍待实测。 [截图历史验收](../out/verification/Spark233Todo-155a84fef04943d9ac6741996a9de841/result.json)
- 最新 Windows x64 Release 串行回归 53 项通过、0 失败、20 项默认跳过。便携包 49 个文件通过 SHA-256 校验，包内主程序与本轮构建一致。
- 在当前 Windows 输入桌面对超级面板分别走两种关闭路径，并用 `EVENT_SYSTEM_FOREGROUND` 记录前台窗口归属。两轮定向热键唤出与收起共采样 75 次，前台保持不变。调用 UI Automation 关闭按钮时记录到一次超级面板前台事件，窗口随后收起。分别试过 Win32 非激活隐藏和直接绑定无障碍动作，两种方案均复现该事件，试验代码已撤回。两次正式复测均确认退出后热键释放。被动键盘路由仍需接入原版使用的 `PanePanelKeys`，无障碍关闭的前台切换仍待定位。 [热键路径](../out/verification/SuperInputDesktop-e5a5a213722843dd87b795d62709abdc/result.json) · [无障碍路径](../out/verification/SuperInputDesktop-5a5dbb7c528b4f61b44a36741101fd31/result.json)
- 超级面板接入原版 `PanePanelKeys`，区分选区和主页的键位。Windows 原生路由限定在打开时的源前台窗口，切换前台后停止接管新按键。关闭、停用模块和退出会释放路由，无法接管时沿用原版激活显示。真实输入桌面使用定向消息两次验证被动 Esc 收起、旧通知无法关闭重开的面板、热键再次收起及退出释放。两轮共采样 204 次，前台未变。另一次 UI Automation 复测在首次唤出阶段出现超级面板设置窗口，未走到关闭，原因待查。物理键和 UI Automation 关闭的焦点仍待验收。原生 DLL、严格 Clippy、Rust Release 构建和便携打包通过，49 个文件通过 SHA-256 校验。 [首次定向复测](../out/verification/SuperInputDesktop-fcf89a19d5a84618884151d4efd6cd6d/result.json) · [第二次复测](../out/verification/SuperInputDesktop-eb482498d15b4f85ac0f63a09ad398e0/result.json) · [UI Automation 复测](../out/verification/SuperInputDesktop-88baf67351494dfba004ba375131f18d/result.json)
- 超级面板复用原生 `PaneReadDialog` 和目录跳转服务。场景识别顺序为文件选区、文件对话框、文字选区、主页。文件对话框显示应用名和类型，分组列出打开的 Explorer 目录和最近目录。真实输入桌面关闭内联搜索后，UI Automation 读到「打开」对话框的场景标题和前 8 个目录按钮。激活前远程桌面客户端取得前台，定向键盘通知使面板收起，原对话框停留在原目录。同一便携包的主页复测中，定向 Esc、热键收起及热键释放通过，195 次采样内前台保持一致。 [对话框复测](../out/verification/SuperDialogDesktop-4b4266874496491fb0818b3996856e35/result.json) · [主页复测](../out/verification/SuperInputDesktop-002b3be1860740ed866bd245bf3349e7/result.json)
- 非活动 Windows 桌面使用真实「打开」和「另存为」对话框。诊断构建指定来源窗口和唤出位置，通过定向键盘路由与 UI Automation 按钮分别验证方向键加 Enter、数字键及按钮跳转。地址栏读回目标路径，另存为仍打开并保留原文件名。关闭最近目录开关后核对列表为空，Esc 收起面板，源对话框仍停留在原目录。726 次采样中测试进程未成为输入桌面的前台。 [隔离桌面复测](../out/verification/SuperDialogIsolated-08cab684806c458686627e9dbeac143a/result.json)
- 正式便携包在 Windows 输入桌面验证超级面板主页。空状态可通过 UI Automation 调用「添加」，设置窗口取得前台。五个常用应用按保存顺序显示，末行第一格宽 84 DIP、高 76 DIP，像素读回对应的五张测试缓存图标。空状态和已添加状态下均核对四个工具位于固定列。定向数字 5 启动第五个测试应用，Down、Down、Right、Enter 进入工具区并打开桌面便签。两轮共采样 853 次，调用「添加」时记录到超级面板前台事件，打开便签时记录到便签卡片前台事件。退出后测试热键释放。 [主页复测](../out/verification/SuperHomeDesktop-6aeca91ff70f476bb69ee60565caf176/result.json)
- 超级面板增加原生前台事件监听。三扇真实测试窗口复测确认唤出保留来源焦点，同进程内换窗保留面板，切换进程后即使没有新按键也收起。重开后过期通知失效，当前 Esc 可收起，目标窗口保留焦点。完整复测 93 次采样内超级面板均处于后台。另一次用 UI Automation 调用关闭的调试记录捕获到超级面板短暂取得前台，以及随后调用 Win32 恢复来源焦点，激活起因待查。 [切换焦点复测](../out/verification/SuperFocusDesktop-815231d482f845cbba1159a428c74790/result.json) · [无障碍关闭调试](../out/verification/SuperInputDesktop-40c39264163a4d648acd0a98d1f6c100/result.json)
- 原生 DLL 与 Rust Release 构建通过，Rust 回归 53 项通过、20 项跳过，便携包 49 个文件通过 SHA-256 校验。原版 PanelKeys 独立测试套件的 `routing row` 断言在原版和当前仓库源码上均失败。 [原版测试结果](../out/verification/panel-keys-native/original-assertions.txt) · [当前测试结果](../out/verification/panel-keys-native/assertions.txt)
- 网络流量使用 608 × 464 DIP 主窗口的实时与历史页签，连接查询在独立的 550 × 370 DIP 窗口。非活动 Windows 桌面用 UI Automation 验证从进程排行打开连接窗口，刷新并读回回环夹具的 TCP 监听端口，切到 UDP 后读回本地端口。按定向 Ctrl+W 关闭连接窗口后，实时窗口仍可用。历史按最近一小时查询并切回实时，重新进入历史时保留结果，Ctrl+W 关闭主窗口。Win32 最小跟踪尺寸扣除框架后，客户区为 500 × 320 DIP 和 380 × 290 DIP。历史应用关键字、分页、窗口重开尺寸及活动桌面焦点交接仍待验收。 [流量复测](../out/verification/Spark233Checkd626c27526fa4a0190c48235991315a9/result.json)
- 流量历史接入按时间与应用切换、15 分钟至 7 天的相对区间、服务端关键字和四种应用排序。过滤时总流量仍显示全部应用的累计。非活动桌面用 Windows UI Automation 和已安装的 PaneTraffic 复测真实游标的第 2 页，核对 Python 关键字及无匹配结果，按应用名称升序并回到第 1 页。两扇窗口的尺寸与关闭快捷键一并通过。日历区间、历史清理、窗口重开尺寸及活动桌面焦点交接继续验收。 [流量历史复测](../out/verification/Spark233Checke64aea8f33e240f0b65401918d94eaea/result.json)
- 流量历史补齐今天、昨天、本月、自定义日期与清理确认，并在同一会话恢复关闭前的普通窗口尺寸和位置。非活动桌面的正式便携包验证日期查询、取消确认和窗口重开。确认清理在隔离测试管道及独立数据库执行，UI 收到服务确认并重新查询，数据库核对当前账户测试记录已清理，另一范围的测试记录保留。活动桌面焦点交接仍待验收。 [便携包复测](../out/verification/Spark233Checke9cc9ece517b41f39e242ff761d76443/result.json) · [隔离清理复测](../out/verification/Spark233Check78ec8936f8084045bab3715e0413236d/result.json)
- 定时关机窗口采用原版 420 × 400 DIP 和两种时间输入模式。非活动 Windows 桌面的便携包探针核对 15、30、60、120 分钟预设、无效输入、指定时刻的次日预览、Enter 排程、倒计时刷新、Esc 保持窗口和 Ctrl+W 收起。重开后可修改计划，提醒可延后十分钟并取消。复测为测试排程。 [定时窗口复测](../out/verification/Spark233Check60af7fc65c284728ad866d3897f6e08e/result.json)
- 手势及超级面板补齐应急退出，首选 `Ctrl+Alt+F12`，注册失败时尝试 `Ctrl+Shift+F12`。当前 Windows 桌面使用独立便携包实例，用真实 Windows 热键注册检查和定向 `WM_HOTKEY` 验证退出及释放。双重占用时通过 UI Automation 读到提示，两模块均停用时两组热键可供其他应用使用。295 次采样中前台保持不变。物理按键仍待验收。 [应急退出复测](../out/verification/GestureEmergencyDesktop-0c61f74ed22d43fabc4aea9a1d33983d/result.json)
- 鼠标线程启动时应用手势与超级面板开关，并恢复 WGestures 共存提示。当前桌面诊断 DLL 模拟进程启动、退出和重新启动，UI Automation 读到一次提示，并在竞争期间验证应急退出仍可用，581 次采样时前台保持不变。Release 原生钩子隔离回归、严格 Clippy 和 53 项常规回归通过，便携包 49 个 SHA-256 一致。实际双程序共存待实机验收。 [共存提示复测](../out/verification/GestureEmergencyDesktop-2f7d6301831347f7bcb4d1216c1062c4/result.json)
- 当前桌面再次复现通过 UI Automation 关闭超级面板时短暂取得前台。调试符号确认 `SetForegroundWindow` 的调用目标是原窗口，调用来自关闭前的焦点归还。探测期间未捕获面板调用 `SetActiveWindow` 或 `SetFocus`，激活起因待查。 [复测](../out/verification/SuperInputDesktop-0cbc495a8f0c413fadc02403c8d41f3a/result.json) · [调试栈](../out/verification/SuperInputDesktop-0cbc495a8f0c413fadc02403c8d41f3a/native-focus.txt)
- 翻译窗口使用本机回环流式服务复测。Ctrl+Enter 提交相同原文，服务收到第二次请求，UI Automation 读回译文。两级 Esc 及 Ctrl+W 通过定向按键复测。 [翻译快捷键复测](../out/verification/Spark233Todo-dd9e4edc04c74066849a0ebcd2dc52d8/result.json)
- AI 对话改用多行输入框的提交事件。非活动桌面用定向按键和 UI Automation 验证 Shift+Enter 换行、Enter 向本机回环提供方提交一次、显示流式答复、Esc 停止生成并断开连接、Ctrl+N 新建对话及 Ctrl+W 关闭。 [AI 快捷键复测](../out/verification/Spark233Todo-f3508d596db5487aa70601a5d05c4d50/result.json)
- 启动器 AI 卡片用定向 Tab 和 UI Automation 在非活动桌面复测。已完成时聊天窗口显示原问题、完整附件和答复，回环服务收到带有该问答的追问。卡片请求失败后，聊天窗口自动提交同一原问题和附件。UI Automation 读到聊天输入框可聚焦，实际键盘焦点交接、贴回与复制仍待真实桌面复测。 [问答续接](../out/verification/LauncherAttachmentAi-54297a79b09e49b7b2dd899ddefc7edb/result.json) · [失败后续接](../out/verification/LauncherAttachmentAi-43416beb2b434c96a8ca69751edb5511/result.json)
- 启动器翻译卡片用定向 Tab 打开翻译窗。非活动桌面的 UI Automation 读回两行原文和译文，回环提供方确认卡片和翻译窗分别使用配置的翻译模型请求同一原文。 [翻译续接](../out/verification/LauncherAttachmentAi-6ad8697652084991bd1c412433b6f6e5/result.json)
- 启动器的网页搜索按设置选择默认引擎，旧配置沿用列表首项。查询按原版的 URI 组件规则编码。设置提供添加、删除、设为默认、记住搜索和清空历史操作。非活动桌面的 UI Automation 验证默认引擎写入、默认项禁止删除和自定义引擎写入。Rust 回归验证关键字匹配、默认引擎读回和多行查询编码。实际浏览器打开待验收。 [搜索引擎设置](../out/verification/LauncherSettings-6900cffc9896428baa45e53a7ae2f49b/result.json)
- 非活动桌面用 UI Automation 从两行文字附件触发网页搜索。Windows Shell 调用了临时测试协议的接收程序，收到配置为默认的第二个引擎所生成的地址。空格和换行分别编码为 `%20` 和 `%0A`，历史保存了原文，启动器随即收起。探针退出时注销临时协议，系统默认浏览器的实际跳转待验收。 [网页搜索复测](../out/verification/LauncherTextActions-9f11092b1d684aff84a6aea9adb7fea6/result.json)
- 启动器从文件附件打开所在文件夹时，使用原版的 `SHParseDisplayName` 和 `SHOpenFolderAndSelectItems`。非活动桌面删除测试目标后用 UI Automation 触发操作，读到 Shell 错误 `0x80070002`，附件动作仍可见。资源管理器的实际选中项待复测。 [文件缺失复测](../out/verification/LauncherFileActions-22f760db6c7e47ebba35fbaf184a8c41/result.json)
- 从非活动桌面触发「打开所在文件夹」后，启动器收起。该桌面的 UI Automation 和 Shell 自动化均未读到两个现存测试文件的选中状态。最后一轮读回时，输入桌面的前台窗口与测试前一致。资源管理器选中仍待输入桌面验收。 [现存文件复测](../out/verification/LauncherFileActions-37f46ec9e648493398f9f91f77c0fc12/result.json)
- 非活动桌面从回环提供方加载 64 段回答，定向投递 Page Up、↑、↓ 和 Page Down，通过 UI Automation 核对位置。单步移动 72 像素，整页移动 675 像素，最终回到回答底部。 [AI 卡片翻页复测](../out/verification/LauncherAttachmentAi-d2b247830c594f328e8c766a76cd676a/result.json)
- 启动器 AI 卡片按实际内容调整高度。结果预留两行，超过原版的工作区预算后只在结果区滚动。原文预览沿用原版三行，完整内容仍用于请求和无障碍读回。新版在非活动桌面测得短答窗口高 277 像素，64 段长答高 792 像素，翻页时原文和底栏位置保持固定，单步移动 72 像素，翻页保留一行。短答的 Tab 续接和追问复测同时通过。 [短答](../out/verification/LauncherAttachmentAi-38d444758f804d778f8b9d8eabcb81f7/result.json) · [长答](../out/verification/LauncherAttachmentAi-32457d989e2640ba826de17119893312/result.json)
- 启动器 AI 卡片标题行显示动作图标及请求使用的模型，底栏显示五组快捷键提示。非活动桌面通过 UI Automation 读到摘要和翻译分别使用配置的模型，并验证底栏操作可访问、重新生成与 Tab 续接可用。缺少 API 密钥时卡片提示配置密钥，打开提供方设置后收起启动器，回环服务未收到请求。 [聊天模型和底栏](../out/verification/LauncherAttachmentAi-a878b47629e34e56985541072fb9ef25/result.json) · [翻译模型](../out/verification/LauncherAttachmentAi-e266069130f64156ae2296fff8995972/result.json) · [未配置密钥](../out/verification/LauncherAttachmentAi-93d983658d3746f3aa3bdde820648c1f/result.json)
- 超级面板的目录跳转失败后使用非激活手势提示。新版探针通过 UI Automation 读到真实文件对话框的起始目录，Windows 拒绝授予该测试窗口前台，跳转未触发。另一轮热键冲突复测验证了共用提示的无障碍文本，166 次采样中前台未变化。 [前台复测](../out/verification/SuperDialogDesktop-9fb9bbb3a29642ba9031c54be758f608/result.json) · [共用提示复测](../out/verification/GestureEmergencyDesktop-5d42d00af782449197ae0bcb42707d36/result.json)
- 主交互桌面使用关闭自动聚焦的原生 UI Automation 客户端调用超级面板目录按钮。真实「打开」和「另存为」均进入夹具目录并保持打开。两轮共 119 次采样，前台始终是对应的文件对话框，测试结束后热键释放。默认自动聚焦的 .NET 客户端在另一轮使超级面板短暂接焦。 [原生无障碍复测](../out/verification/SuperDialogDesktop-73e0e74b87934a7598068576c41f30ba/result.json) · [.NET 探针前台记录](../out/verification/SuperDialogDesktop-29daa0c3f4a643199ba223d47393be46/result.json)
- 主交互桌面以 Windows 合成 Alt+2 从剪贴板覆盖选入第二条未固定测试记录，随后焦点归还启动器。直接切回启动器时只收起剪贴板。外部窗口取得焦点时，启动器按「失焦时收起」设置处理，开启和关闭均通过。实体鼠标点击、实体键盘和图片复制读回仍待验收。 [失焦收起开启](../out/verification/LauncherClipboardExtra-52d77b2247f54a7d927751aa9ec43cd3/result.json) · [失焦收起关闭](../out/verification/LauncherClipboardExtra-1759a6be89ad4e928eaa707a953ecca4/result.json)
- 旧包的超级面板关闭按钮在 .NET `InvokePattern` 复测时短暂取得前台，原生 UI Automation 五轮 324 次采样保留来源前台。启动原版程序后，从无障碍树确认主页有「添加」，没有独立关闭按钮，定向热键可收起。spark233 按原版移除额外的关闭按钮和主页空标题行，保留选区拖动及对话框标题。新版的活动桌面复测用 UI Automation 核对结构，通过定向 Esc 和热键关闭并重开，168 次采样中前台保持不变。实体输入和讲述人待实机验收。 [原版对照](../out/verification/OriginalSuperFocus-9e83fdf11eb546e3a22ff14927606b0d/result.json) · [旧包 .NET 调用](../out/verification/SuperInputDesktop-d593a6ae00504db48e5f7abd5ff430e0/result.json) · [新版 Esc](../out/verification/SuperInputDesktop-ef76e20e051442c8a2cf86282d6b5d2d/result.json)
- 启动器、剪贴板和分词接入原版左右 Shift、Ctrl、Alt 的双击识别器，并在「热键与模块」提供文本配置与全屏暂停选项。保存和重启后验证三项设置、线程启动及定向通知分派。恢复组合键时释放原生键盘钩子，分派忽略旧配置的通知。原版的 107 项原生断言在当前原生源码上通过。实体双击及实际全屏前台待复测。 [设置复测](../out/verification/Spark233Todo-b9633830f74e46039a4845ac733d086b/result.json) · [启动复测](../out/verification/Spark233Todo-543d73df07334e47861b188cf73fbc20/result.json)
- 设置页增加宿主热键的按键录入入口。通过 UI Automation 启动录入并投递定向按键，复测组合键直接保存、左右修饰键双击、重复提示、Esc 取消和窗口失焦时恢复注册。实际物理按键待验收。 [按键录入复测](../out/verification/Spark233Todo-9e85dd2f7e2541aaa068f7333ee03ec6/result.json)
- 设置窗口对齐默认 900 × 620 DIP、最小 760 × 520 DIP 和 216 DIP 左侧导航，并在右侧显示当前分区标题。新版从指针所在显示器的工作区定位，使用普通任务栏窗口。隔离桌面的 Win32 复测确认标题区命中为拖动区、关闭按钮仍命中客户区，调整尺寸、最大化、最小化及还原均通过。分别用定向 Esc、窗口关闭消息和 UI Automation 收起再重开，录入热键时 Esc 优先取消。当前复用隐藏窗口，真实跨屏拖动和混合 DPI 待验收。 [窗口复测](../out/verification/Spark233Todo-c4555c70da704a7c9cbf485f971604a7/result.json) · [录入复测](../out/verification/Spark233Todo-30b736e6f2e7417594e410798aadb4cd/result.json)

- 修复启动器 AI 卡片的焦点交接。Tab 先显示并激活聊天或翻译窗口，再收起启动器，二级窗口保留原窗口作为返回目标。剪贴板历史命令也保留来源窗口，附件转交复用同一条路径。主交互桌面确认 Tab 取得实际输入焦点，两个剪贴板入口的 Enter 均替换编辑器选区并恢复焦点。完整回答已从 Unicode 剪贴板读回，默认浏览器访问了完整编码的回环搜索地址。AI 请求使用回环提供方。 [Tab 聊天](../out/verification/LauncherAttachmentAi-fe17c463f9a748bbb74b54f543c28e50/result.json) · [Tab 翻译](../out/verification/LauncherAttachmentAi-dbb652a8d1da4a36923595e33bbb7070/result.json) · [命令贴回](../out/verification/LauncherAttachmentAi-bc7f9b30be1d4a2ba22667a877418a87/result.json) · [热键贴回](../out/verification/LauncherAttachmentAi-26006320c111490bbf9f89f840485c44/result.json) · [复制回答](../out/verification/LauncherAttachmentAi-b0e8aadc38624f28b7c4d0e5c674017b/result.json) · [浏览器](../out/verification/LauncherTextActions-cad48605a7b54ca6b52ca1c577aec134/result.json)
- 最终便携包通过启动器附件回归。非活动桌面使用 Windows 剪贴板原生格式读回 PNG 和 24 位 CF_DIB，PNG SHA-256 与夹具相同，六个像素均匹配，随后恢复原剪贴板。另存为也导出相同 PNG，Shell 打开两条文件附件均启动各自的夹具。活动桌面的两种失焦设置与 Windows 合成 Alt+2 均通过。便携包 49 个文件通过 SHA-256 校验，主程序哈希与 Release 构建一致。 [复制图片](../out/verification/LauncherImage-1c0fd547d72f434abece983e684d8cc6/result.json) · [另存为](../out/verification/LauncherImage-7156ef7e499945db9df49809fd5c3846/result.json) · [打开文件](../out/verification/LauncherFileActions-ecac64997ae545f582b6933194b8646f/result.json) · [失焦收起开启](../out/verification/LauncherClipboardExtra-529bd993253342e9a8ec71ec093d1cc6/result.json) · [失焦收起关闭](../out/verification/LauncherClipboardExtra-dd635e35d1d94aeaabf389fdb416b765/result.json)
- 主交互桌面的系统「打开」和「另存为」对话框触发文件夹跳转。两组自定义热键随对话框注册，内联工具栏自然出现，使用原生 UI Automation 展开并读到最近目录时保留对话框前台。Windows 合成 Ctrl+Alt+Shift+F8 打开目录菜单，原生 UI Automation 选择目录后从对话框读到目标标记文件，原对话框保持前台。关闭对话框后工具栏隐藏且组合键释放。双 Explorer 窗口及内联输入框的键盘焦点交接仍待验收。 [活动桌面复测](../out/verification/FolderJumpDesktop-2154f8f7746e44ec97487316afa13201/result.json)
- 使用 Arke 自带的资源管理器显示命令打开两个独立测试目录。启动器的附件定位动作将两扇原生 Explorer 窗口从原选中项切换到本轮新建附件，UI Automation 读回准确选中项。双窗口下，Windows 合成自定义直跳热键在打开和另存为对话框中均启动目录菜单，目录菜单和内联工具栏都列出两扇 Explorer 窗口的目录。UI Automation 聚焦内联输入框后，Windows 合成 Esc 将焦点归还原对话框。 [Explorer 选中](../out/verification/LauncherFileActions-b2caf578498f4ccca8f4cd3805d9e81c/result.json) · [双 Explorer 复测](../out/verification/FolderJumpDesktop-5e5655e9fc2d41a2a634291e2e5b2223/result.json)
- 在 Windows 输入桌面的 Explorer 选区用定向热键打开超级面板，并调用原生 UI Automation 复制所选文件的路径及名称。Windows Unicode 剪贴板读回完整路径和文件名，完成后恢复原剪贴板。83 次采样均为同一个 Explorer 前台窗口，退出后测试热键释放。 [超级面板文件复测](../out/verification/SuperFilesDesktop-95c6665e2b9144d2b7c25e729a5913fb/result.json)
- 用工作区内的 .NET 10 SDK 重建独立安装 EXE。便携包与安装载荷分别核对 49 个文件，安装包外层核对 5 个文件，全部匹配各自的 SHA-256 清单。非活动桌面运行独立安装 EXE 的更新入口，替换旧工作区的便携主程序并重新启动，复核全部 49 个更新文件，独立用户数据保留。 [本地升级复测](../out/verification/SetupPortableUpdate-01a38e075e1148daa15a330cdec18243/result.json)
- 2026-12-08 补齐剪贴板筛选图标，应用改用 GPUI Kit 完整图标资源。记录采用来源和时间、收藏与固定按钮、Alt 数字提示、类型图标及独立预览行。GPUI Kit 当前列表要求等高行，图片按统一行高显示。隔离桌面截图核对六个筛选图标和混合记录，UI Automation 核对行按钮并验证图片 PNG、CF_DIB 复制及剪贴板恢复。图片另存为探针当前在改动前后均未写出目标文件，待主桌面复核。 [截图](../out/verification/ClipboardVisual-ff2a8627668d47d690555ab86d58f7d4/clipboard.png) · [复制验收](../out/verification/ClipboardVisual-ff2a8627668d47d690555ab86d58f7d4/result.json)
