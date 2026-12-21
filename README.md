# RayCN —— Rust 编写的中文 macOS 启动器

替代 Spotlight，参考 Raycast 的交互方式，界面全中文，搜索支持**拼音**。

## 功能

| 功能 | 用法 |
|---|---|
| 应用搜索 | 中文名 / 全拼 / 首字母 / 英文名都能搜：`微信`、`weixin`、`wx`、`xtsz`（系统设置）、`vsc`（Visual Studio Code），显示真实应用图标 |
| 计算器 | 直接输入算式：`1024*3/4`、`(1+2)^3`、`sqrt(2)`、`3×（2+1）`，回车复制结果 |
| 单位换算 | `10 km to mi`、`37.5 c`（自动换算成华氏度）、`5 斤`、`3 GB in MB`、`100 平方米是多少亩`、`60 mph to km/h`：长度、质量、面积、体积、数据、时间、速度、温度，含市制单位 |
| 汇率 | `100 美元`、`100 usd to cny`、`$100`、`1000 日元是多少人民币`、`1.5万 港币 to 美元`；30 多种货币，支持中文名，汇率每 12 小时自动更新 |
| 时区 | `东京时间`、`time in london`、`下午3点 纽约 转 北京`、`3pm tokyo in beijing`、`15:00 to 伦敦`、`世界时间` |
| 日期 | `100 天后`、`3 周前`、`2 个月后`、`in 30 days`、`距离 2027-01-01`、`12月25日是星期几` |
| 进制 / 百分比 | `0xff`、`255 to hex`、`0b1010`、`15% of 200`、`200 + 15%`、`300 打 8 折` |
| Emoji | `em 关键词`：中文 / 拼音 / 英文都能搜（`em 笑`、`em xin`、`em cat`），用系统的彩色 Emoji 字体显示，回车插入到前一个应用，常用的排在前面 |
| 运行命令 | `> 命令` 或 `$ 命令`（中文输入法的 `》` `￥` 也行），回车在 RayCN 里运行、输出实时显示，Cmd+回车 在终端中运行（见下文） |
| AI 对话 | `ai 问题` 或 `?问题`，流式显示回答，支持连续对话；**自定义大模型**（DeepSeek、通义、Kimi、智谱、OpenAI、本地 Ollama 等任意 OpenAI 兼容接口），Tab 切换模型；内置「润色 / 总结 / 解释代码…」等 AI 命令处理剪贴板文本 |
| 翻译 | `fy 文字`，**走大模型**，停止输入后自动翻译；中文→英文、外文→中文，`fy ja 你好` 指定语言；`Ctrl+Option+Y` 翻译任意应用中选中的文字 |
| 听写 | `dt` 或 `Ctrl+Option+V`，使用 **macOS 本地语音识别**（离线），实时显示，说完停顿自动结束，回车粘贴到前一个应用；也可以一键启动系统自带听写 |
| 文本片段 | 常用文本一键插入：直接搜名称，或 `sn 关键词`；在任意应用里输入 `;mail` 这样的关键词**自动展开**；支持日期、剪贴板、光标位置等占位符（见下文） |
| 剪贴板历史 | 输入 `cb`（或搜「剪贴板」/ 菜单栏图标），记录**文字、图片、文件**，回车粘贴到前一个应用，Cmd+回车 仅复制，Cmd+Delete 删除一条；`cb 关键词` 过滤，`cb 图片` / `cb 文件` 只看一类 |
| 窗口管理 | 搜「左半屏」「最大化」「zbp」…，或直接用全局快捷键（见下表） |
| 文件搜索 | **直接输入文件名**就会在结果里显示匹配的文件；`f 关键词` 查看全部。**自建索引**（毫秒级、实时跟随文件变化，不依赖 Spotlight）+ Spotlight 补充；支持**拼音**（`f jl` → 简历.pdf）、扩展名（`f 报告 .pdf`）、类型（`f #图片`）、文件夹 + 文件名（`f 项目 方案`）；显示缩略图、大小、修改时间；`Cmd+Y` 快速预览，`Cmd+回车` 在访达中显示，`Shift+Cmd+C` 复制路径，`Tab` 切换排序；`fc 关键词` 全文搜索 |
| 动作面板 | 选中任意一项按 **`Cmd+K`**（或右键）：复制路径 / 名称、用其他应用打开、在终端中打开、显示简介、移到废纸篓、退出应用、用其他浏览器打开链接、问 AI、翻译、置顶、设置别名…；打字筛选（支持拼音） |
| 脚本命令 | **兼容 Raycast Script Commands**：带 `@raycast.title` 等注释的脚本放进脚本文件夹就能搜到；支持 4 种输出方式、最多 3 个参数（文本 / 密码 / 下拉）、Emoji 或图片图标、需要确认、全局快捷键；bash、Python、Node、AppleScript 等都可以 |
| 快捷链接 | 自定义网址、搜索模板、文件夹、应用深度链接；链接里写 `{query}`，输入「关键词 空格 内容」直接打开，例如 `tb 机械键盘`。自带淘宝、京东、小红书、抖音、微博、YouTube、维基百科、高德地图 |
| 别名 / 置顶 / 快捷键 | 给应用、命令、快捷链接、片段、AI 命令、文件设置**别名**（输入别名排第一）、**置顶**（显示在首页、搜索时靠前）、**全局快捷键**（例如 `Ctrl+Option+W` 打开微信，再按一下隐藏）；选中后 `Cmd+Shift+P` 置顶，`Cmd+Shift+E` 设置 |
| 网页搜索 | 任意输入的结果末尾都有 **百度、必应、360、Google** 四个搜索项；也可以用前缀直接搜（见下表） |
| 打开网址 | 输入 `github.com` 之类的域名直接打开 |
| 系统命令 | 锁屏、睡眠、重启、关机、退出登录、清空废纸篓、深色模式、静音、音量（`音量 30`）、**保持唤醒**、推出磁盘、截图（含截图到剪贴板）、Wi-Fi 开关、复制 IP、清除 DNS 缓存、显示隐藏文件、隐藏桌面图标、程序坞 / 菜单栏自动隐藏、重启访达 / 程序坞、隐藏其他应用、退出所有应用、强制退出窗口、屏幕保护、电池状态、系统信息，以及 16 个系统设置面板（Wi-Fi、蓝牙、显示器、声音、电池、键盘、隐私与安全性……） |
| 退出应用 | `quit 关键词`：列出正在运行的应用，回车退出，Cmd+回车 强制退出 |
| 菜单栏图标 | 放大镜图标：打开 RayCN、剪贴板历史、重新扫描应用、打开配置、退出 |
| 使用频率排序 | 常用的应用/命令在搜索时自动排在前面；输入框为空时先显示使用方法，下面是常用项 |

危险操作（重启、关机、退出登录、清空废纸篓、清空剪贴板历史）需要**连按两次回车**确认。

### 搜索引擎前缀（前缀 + 空格 + 关键词，例如 `bd 今天天气`）

| 引擎 | 前缀 |
|---|---|
| 百度 | `bd` / `baidu` / `百度` |
| 必应（中国） | `by` / `bing` / `必应` |
| Bing 国际版 | `bi` / `bingi` |
| 360 搜索 | `so` / `360` |
| Google | `gg` / `google` / `谷歌` |
| GitHub / 知乎 / B站 | `gh` / `zh` / `bili` |
| 必应翻译（网页）/ crates.io / docs.rs | `bfy` / `crates` / `rs` |

末尾显示哪些引擎、按什么顺序，由配置项 `default_engines` 决定，默认 `["bd", "by", "so", "gg"]`。

### AI 对话、翻译、听写

**1. 配置大模型**：打开设置 →「AI 模型」，选一个模板，填上 API Key，点「测试连接」，再点「保存」。也可以直接写在配置文件里：

```json
"ai_providers": [
  { "name": "DeepSeek", "base_url": "https://api.deepseek.com/v1", "api_key": "keychain:deepseek", "model": "deepseek-chat" },
  { "name": "通义千问", "base_url": "https://dashscope.aliyuncs.com/compatible-mode/v1", "api_key": "sk-…", "model": "qwen-plus" },
  { "name": "Ollama 本地", "base_url": "http://localhost:11434/v1", "api_key": "", "model": "qwen2.5:7b" }
],
"ai_default": "DeepSeek"
```

- 任何 **OpenAI 兼容**（`/v1/chat/completions`）的服务都可以加：豆包、硅基流动、OpenRouter、LM Studio、vLLM……模型名称以服务商文档为准
- `api_key` 三种写法：直接写 `"sk-…"`；`"env:DEEPSEEK_API_KEY"` 读环境变量；**推荐** `"keychain:deepseek"` 从「钥匙串」读取，Key 不会明文留在配置文件里：
  ```bash
  security add-generic-password -s raycast-cn -a deepseek -w '你的 API Key'
  ```
- 访问海外服务需要代理：`"ai_proxy": "http://127.0.0.1:7890"`
- 可选：`"temperature": 0.7`；`ai_system_prompt` 系统提示词；`ai_history_turns` 连续对话带几轮上下文

**2. AI 对话**：`ai 问题`、`问 问题` 或 `?问题`，回车发送

| 操作 | 作用 |
|---|---|
| 回车 | 发送；生成中再按回车 = 停止；完成后回车 = 复制回答 |
| Tab | 切换模型（DeepSeek → 通义 → …） |
| 继续输入 `ai 追问` | 带上前几轮对话继续问；也可以选「在新对话中问」 |
| 选中任意一行回车 | 复制这一行；还有「粘贴回答到前一个应用」「重新生成」「新对话」 |
| `Ctrl+Option+A` | 随时打开 AI 对话 |

**AI 命令**：先复制一段文字，再搜「润色文本」「修正错别字和语法」「总结要点」「解释代码」「翻译成英文」「帮我写回复」（或输入 `ai ` 从列表里选）。可以在配置 `ai_commands` 里自己加，提示词支持 `{clipboard}` `{date}` 等占位符（和文本片段一样），`provider` 可以指定用哪个模型：

```json
{ "name": "写周报", "prompt": "根据下面的工作记录，写一份简洁的周报（{date}）：\n\n{clipboard}", "provider": "DeepSeek" }
```

**3. 翻译**（走大模型）：`fy 文字` 或 `tr 文字`，停止输入约 0.6 秒后自动翻译（`translate_live`）

- 自动判断方向：含中文 → `translate_to_foreign`（默认英语），其他 → `translate_to_native`（默认简体中文）
- 指定语言：`fy ja 你好`、`fy en 你好`，支持 `en zh tw ja ko fr de es ru`（也可以写 `日` `韩` `英`）
- 回车复制译文，也可以「粘贴到前一个应用」直接替换选中的文字，或「让 AI 解释这段话」
- `translate_provider` 可以单独指定翻译用的模型（例如便宜快速的模型），留空 = 当前模型
- **`Ctrl+Option+Y` 翻译选中文本**：在任意应用里选中文字后按下，自动复制并翻译（多段文字会合并成一行）

**4. 听写**（macOS 本地语音识别）：输入 `dt`，或按 `Ctrl+Option+V`，或从菜单栏图标「开始听写」

- 识别结果实时显示，说完停顿 2.5 秒自动结束（`dictation_silence_secs`），也可以按回车立即结束
- 完成后：回车粘贴到前一个应用 / 复制 / 问 AI / 翻译 / 重新听写
- 默认**只用本地离线识别**（`dictation_on_device_only`），语音不会上传。需要在「系统设置 → 键盘 → 听写」里打开听写并下载对应语言；本地不支持时会提示，可以把这一项改成 `false` 允许联网识别
- 其他语言：`"dictation_locale": "en-US"`（粤语 `zh-HK`、日语 `ja-JP`……）
- 「改用系统听写」：在前一个应用里直接启动 macOS 自带听写，文字直接输入到光标处
- 听写组件 `raycn-dictate` 是用 Swift 写的小程序（`helpers/dictate.swift`），`cargo build` 时自动编译，需要 **Xcode 命令行工具**（`xcode-select --install`）。没有的话编译时会给出警告，其他功能不受影响

**权限**：第一次听写会请求「麦克风」和「语音识别」权限。用 `cargo run` 运行时请求的是**终端**的权限；如果终端里一直报权限错误，用 `bash scripts/bundle.sh` 打包成 RayCN.app 运行（打包后的应用带有权限说明，最稳定）。

**快捷键**：`ai_hotkey`（默认 `ctrl+alt+a`）、`translate_hotkey`（默认 `ctrl+alt+y`）、`dictation_hotkey`（默认 `ctrl+alt+v`），留空 = 不注册；和其他软件冲突时底栏会提示。

### 文本片段

片段保存在 `~/Library/Application Support/raycast-cn/snippets.json`（第一次运行自动生成 7 个示例），在 RayCN 里搜「编辑文本片段」打开，保存后立即生效：

```json
[
  { "name": "邮件模板", "keyword": ";mail", "text": ["您好，", "", "{cursor}", "", "祝好！", "{date}"] },
  { "name": "公司地址", "keyword": ";addr", "text": "北京市海淀区…" }
]
```

- `name`：名称（支持拼音搜索）；`keyword`：自动展开关键词，可以不填；`text`：内容，多行可以写成数组
- **插入**：在 RayCN 里搜名称或关键词（或 `sn 关键词`），回车插入到前一个应用，Cmd+回车 仅复制
- **自动展开**：在任意应用里输入关键词，例如 `;mail`，会被自动替换为片段内容。建议关键词以 `;` 开头，并在英文输入状态下输入
- **快速新建**：先复制一段文字，再输入 `sn 名称 ;关键词`，选「新建片段」
- 插入后会恢复原来的剪贴板文本（配置 `snippet_restore_clipboard`），并且不会被记进剪贴板历史

| 占位符 | 结果（以 2026-11-28 09:05 为例） |
|---|---|
| `{date}` / `{time}` / `{datetime}` | `2026-11-28` / `09:05` / `2026-11-28 09:05` |
| `{weekday}` | `星期六` |
| `{year}` `{month}` `{day}` `{hour}` `{minute}` `{second}` `{timestamp}` | 年、月、日、时、分、秒、Unix 时间戳 |
| `{date+3}` / `{date-7}` | 3 天后 / 7 天前的日期 |
| `{date:%Y年%m月%d日}` | `2026年11月28日`（strftime 格式，`%A` 星期、`%H:%M` 时间等） |
| `{clipboard}` | 当前剪贴板文本 |
| `{uuid}` | 随机 UUID |
| `{cursor}` | 插入后光标停在这里 |

不认识的 `{…}` 会原样保留，所以 JSON、代码里的大括号不受影响。

**权限**：自动展开需要「系统设置 → 隐私与安全性 → **输入监控**」和「**辅助功能**」两个权限（`cargo run` 时添加你的终端）；授权后约 5 秒内自动生效。只用 RayCN 里回车插入的话，只需要辅助功能权限。不想要自动展开：配置 `"snippet_auto_expand": false`。

### 运行命令

输入 `>` 加命令，例如 `> brew update`、`> git -C ~/proj status`、`> du -sh ~/Downloads`：

| 操作 | 作用 |
|---|---|
| 回车 | 在 RayCN 里运行，输出逐行实时显示；运行中再按回车 = 停止 |
| Cmd + 回车 | 在终端（Terminal / iTerm）的新窗口里运行 |
| 运行结束后，回车选中第一行 | 复制全部输出；选中某一行回车 = 复制这一行 |
| 只输入 `>` | 列出历史命令；↑↓ 选择，Tab 或回车填入 |
| 普通搜索结果末尾 | 「作为命令运行」，一键加上 `>` 前缀 |

- 默认用你的登录 shell（`$SHELL -l -c`，会读 `~/.zprofile`），工作目录是个人文件夹，每次运行都是独立的（`cd` 不会保留，用 `cd 目录 && 命令`）
- 默认 60 秒超时，超时自动结束整个进程组；长时间运行的命令用 Cmd+回车 放到终端里
- `sudo`、`vim`、`ssh`、`top`、单独的 `python3` 等需要交互的命令，默认选项会变成「在终端中运行」
- `rm`、`sudo`、`kill`、`git reset --hard`、`curl … | bash` 等可能有破坏性的命令，需要**连按两次回车**确认
- 输出最多保留 5000 行，列表里显示最后 1000 行；颜色控制符会被去掉
- 如果 PATH 设置在 `~/.zshrc`（例如 nvm），命令可能找不到，可以把配置里的 `shell_args` 改成 `["-l", "-i", "-c"]`，或把 PATH 移到 `~/.zprofile`
- 第一次用 Cmd+回车 时，macOS 会请求控制「终端」的自动化权限，点允许

## 本地知识库（kb）

AI 回答时可以引用你自己的笔记：Obsidian 库、LLM Wiki（一个由大模型维护的 Markdown 文件夹）或者任意 Markdown 笔记文件夹都可以。

| 输入 | 作用 |
| --- | --- |
| `kb 问题` / `知识库 问题` | 先在知识库里检索相关段落，再让 AI 根据资料回答，回答里用 [1] [2] 标注来源 |
| `kbs 关键词` / `搜知识库 关键词` | 只检索知识库，列出相关段落，不调用 AI |

- 设置（Cmd+,）→「知识库」：填写目录（如 `~/know/知识库`），本机打开过的 Obsidian 库可以一键添加；还可以设置排除的目录、最多引用几段、资料总长度，以及「ai 问题」是否也默认引用知识库。页面下方可以直接测试检索效果。
- 引用的资料列在回答下面，回车用 Obsidian 打开原文（没装 Obsidian 就用默认程序打开）。
- 追问很短时（如「那第二步呢？」）会和上一个问题一起检索；「重新生成」会重新检索。
- 检索在本机完成，不需要建索引：每次提问时多线程扫描所有 .md 文件，按标题切段，用 BM25 打分（中文按二元组匹配，标题、标签、文件名额外加分，导航页 MOC 降权），笔记改了马上生效。
- 只有被引用的几段资料会和问题一起发给你选的大模型。账号密码、个人内容可以放进排除目录；用本地模型（Ollama）可以完全离线。
- 目前只读 Markdown；docx、pdf 等原始资料需要先转成 .md（LLM Wiki 的做法就是把它们整理成 wiki 页面）。
- **知识库放在网络盘上**：按修改时间同步到本机缓存（`~/Library/Caches/raycast-cn/kb-mirror`），只复制改过的文件，每 5 分钟检查一次；检索读本机缓存，不用每次从网络读，网络盘断开时也照样能检索。启动 RayCN 或修改知识库目录后会先在后台同步一遍，设置 →「知识库」里能看到同步状态。

## 截图识别文字（OCR）与截图翻译

| 方式 | 作用 |
| --- | --- |
| `Ctrl+Option+O` / 搜「截图识别」 | 拖动框选屏幕区域（空格切换成选窗口，Esc 取消），识别里面的文字并自动复制 |
| `Ctrl+Option+S` / 搜「截图翻译」 | 框选后识别文字，再用大模型翻译（中文→外语，其他→中文） |
| 搜「识别剪贴板里的图片文字」 | 识别复制的图片，或 ⌃⇧⌘4 截到剪贴板的图片 |
| 图片文件 / 剪贴板图片上按 Cmd+K | 「识别图片里的文字」「翻译图片里的文字」 |

- 识别用 macOS 自带的 Vision 框架，在本机完成、不联网；同一行的文字自动合并，段落之间空一行。
- 结果页：回车复制全部，单行回车复制这一行；还可以翻译、粘贴到前一个应用、合并成一段（去掉自动折行）、让 AI 解释、重新截图、打开截图。
- 设置 →「翻译 · OCR · 听写」：识别语言（默认简体中文、繁体中文、英语；日语、韩语等需要 macOS 13 以上）、是否自动复制、屏幕录制权限状态。快捷键在「快捷键」页修改。
- 需要「屏幕录制」权限，否则截到的只有桌面背景：系统设置 → 隐私与安全性 → 屏幕录制，允许 RayCN（cargo run 时是终端），然后重新打开 RayCN。
- 截图保存在 `~/Library/Caches/raycast-cn/screenshots`，只保留最近 30 张；识别结果和搜索一样，关闭窗口后保留一段时间。

## 动作面板（Cmd+K）

选中任意一项按 `Cmd+K`，或者在结果上点右键，右下角会弹出这一项能做的所有操作。`↑↓` 选择，回车执行，直接打字筛选（`fz` 就能找到「复制路径」），`Esc` 或再按 `Cmd+K` 关闭。

| 结果 | 可以做的 |
|---|---|
| 文件 / 文件夹 | 打开、在访达中显示、快速预览、用其他应用打开…（列出能打开它的应用）、复制路径、复制名称、复制文件（可以在访达里粘贴）、在终端中打开所在文件夹、显示简介、移到废纸篓（要确认） |
| 应用 | 打开、在访达中显示、复制路径、显示简介、退出应用（正在运行时） |
| 网址 / 快捷链接 | 打开、复制链接、用 Safari / Chrome / Arc / Edge / Firefox / Brave 打开（装了哪个显示哪个）、编辑快捷链接 |
| 剪贴板记录 | 粘贴、仅复制、问 AI、翻译、删除；图片可以打开、在访达中显示 |
| 计算结果、AI 回答、听写 | 复制、粘贴到前一个应用、问 AI、翻译 |
| 脚本 | 运行、在终端中运行、编辑脚本、在访达中显示、复制路径 |
| 所有能置顶的 | 置顶 / 取消置顶、设置别名和快捷键 |

## 脚本命令（兼容 Raycast）

RayCN 能直接使用 [Raycast Script Commands](https://github.com/raycast/script-commands) 格式的脚本。脚本放进脚本文件夹（默认 `~/Library/Application Support/raycast-cn/scripts`，第一次运行时放了 4 个示例），开头用注释写元数据：

```bash
#!/bin/bash

# @raycast.schemaVersion 1
# @raycast.title 搜索 GitHub 仓库
# @raycast.mode silent
# @raycast.icon 🐙
# @raycast.packageName 示例脚本
# @raycast.argument1 { "type": "text", "placeholder": "关键词", "percentEncoded": true }

open "https://github.com/search?q=$1"
```

| 元数据 | 说明 |
|---|---|
| `title`（必填） | 搜索时显示的名字，支持拼音 |
| `mode` | `fullOutput` 在 RayCN 里显示全部输出 · `compact` 底栏显示最后一行 · `silent` 关闭窗口，用通知显示最后一行 · `inline` 第一行输出直接显示在列表里，按 `refreshTime`（如 `1m`）自动刷新 |
| `packageName`、`description` | 显示在副标题；没写 packageName 时用文件夹名 |
| `icon` | Emoji，或 PNG / JPEG 图片路径（相对脚本所在文件夹） |
| `argument1` ~ `argument3` | 参数：`text` / `password` / `dropdown`（`data` 选项），`placeholder`、`optional`、`percentEncoded` |
| `needsConfirmation` | `true` = 连按两次回车才运行 |
| `currentDirectoryPath` | 工作目录，默认是脚本所在文件夹 |

- **有参数的脚本**：回车后搜索框变成参数输入框（显示参数名，密码参数不显示内容），回车 / Tab 下一个，`Shift+Tab` 上一个，`Esc` 取消；下拉参数直接在列表里选
- **用哪个解释器**：看第一行的 `#!`，没有的话按扩展名（`.sh` `.py` `.js` `.rb` `.swift` `.applescript`…）；不需要 `chmod +x`
- 和「运行命令」用同一个 shell（默认登录 shell），所以 Homebrew 等装的命令都能找到；超时也用「运行命令」里的设置
- 显示输出的脚本可以 `Cmd+回车` 在终端中运行；运行完 `Esc` 返回首页
- 脚本也能置顶、设置别名和**全局快捷键**：不需要参数的静默 / 简洁 / 内联脚本按下快捷键直接在后台运行，用通知显示结果；其他的打开 RayCN
- **用社区脚本**：从 [raycast/script-commands](https://github.com/raycast/script-commands/tree/master/commands) 下载需要的脚本放进脚本文件夹（或者把整个仓库 clone 下来，在设置里加上它的某个子目录）。文件名带 `.template.` 的要先改好里面的配置再去掉 `.template.`
- 设置 →「脚本命令」：添加脚本目录、新建脚本（选好输出方式，自动生成模板并打开）、查看已加载的脚本和没加载成功的原因

不支持的：Raycast 的 TypeScript 扩展（Extensions，基于 React 和 `@raycast/api`）；脚本的网络图标（显示默认图标）；`inline` 的 ANSI 颜色（会去掉颜色显示文字）。

## 快捷链接

在设置 →「快捷链接」里添加，可以从模板选（淘宝、京东、小红书、抖音、微博、YouTube、维基百科、高德地图、百度地图、豆瓣、网易云音乐、Stack Overflow、MDN、npm、PyPI……），也可以自己写：

| 字段 | 说明 |
|---|---|
| 名称 | 搜索时显示的名字，支持拼音搜索 |
| 关键词 | 输入「关键词 空格 内容」直接打开，例如 `tb 机械键盘`；可以不填（用名称作前缀） |
| 链接 | 网址（`https://…?q={query}`）、文件 / 文件夹（`~/Documents/项目`）、应用深度链接（`obsidian://`、`vscode://`、`weixin://`…） |
| 打开方式 | 用哪个应用打开（Safari、Google Chrome、Arc…），留空 = 默认应用 |

占位符：`{query}` 输入的内容（网址里自动编码），`{clipboard}` 剪贴板文本，`{date}` `{time}` 等日期时间（和文本片段一样）。

- 没有 `{query}` 的链接：搜名称，回车直接打开
- 有 `{query}` 的：搜名称后回车会填入「关键词 空格」，接着输入内容再回车；或者直接输入 `tb 机械键盘`
- 关键词不能和内置前缀（`f` `cb` `sn` `ai` `fy` `em` `quit` `bd` `gg`……）重复，保存时会检查
- 设置里可以点「试一下」打开看看

## 别名、置顶与应用快捷键

在 RayCN 里选中任意一个应用、命令、快捷链接、文本片段、AI 命令或文件：

| 按键 | 作用 |
|---|---|
| `Cmd+Shift+P` | 置顶 / 取消置顶：置顶的显示在首页（使用方法下面），搜索时也更靠前 |
| `Cmd+Shift+E` | 打开设置 →「别名与置顶」并选中这一项，可以设置别名、快捷键 |

- **别名**：输入别名时这一项排第一，例如给「微信」设 `wx`、给「Visual Studio Code」设 `code`、给「锁定屏幕」设 `ss`
- **全局快捷键**：在任何应用里按下直接执行
  - 应用：打开 / 切换过去；应用已经在最前面时再按一下 = 隐藏（和 Raycast 一样）
  - 系统命令、窗口布局、不需要输入内容的快捷链接：直接执行
  - 文本片段：直接插入到当前应用
  - 需要输入内容或需要确认的（带 `{query}` 的快捷链接、关机、AI 命令等）：打开 RayCN 并填好
- 也可以在设置 →「别名与置顶」里搜索并添加；快捷键点「录制」直接按组合键，会检查和其他快捷键是否冲突
- 不想在首页看到使用方法：设置 →「通用」→ 关掉「首页使用方法」，首页就直接显示置顶和常用

## 外观与主题

设置 →「外观」（`Cmd+,`）：

- **13 个内置主题**：默认深色、默认浅色、石墨、北欧 Nord、德古拉 Dracula、One Dark、猫布奇诺 摩卡 / 拿铁、Solarized 深色 / 浅色、竹林、GitHub 浅色、樱花、高对比度
- **跟随系统**（默认）：按 macOS 的外观自动切换，浅色和深色分别用哪个主题可以自己选；切换系统外观后 2 秒内跟着变
- **强调色**：9 个预设（蓝、紫、粉、红、橙、黄、绿、青、石墨）或自定义 `#RRGGBB`；选中项、按钮、链接都用这个颜色
- **设置窗口字号**：小 / 标准 / 大 / 特大
- **搜索窗口不透明度**：80% ~ 100%
- 点主题卡片立即预览整个界面；点「保存」生效，不保存直接关闭会恢复原来的主题
- 所有主题的文字对比度都做过检查（`cargo test` 里有对应的测试）

## 设置

按 **Cmd+逗号**，或搜「设置」，或点菜单栏图标 →「设置…」打开设置窗口。所有选项都可以在这里改，点「保存」后**立即生效，不需要重启**：

| 页面 | 内容 |
|---|---|
| 通用 | 唤起快捷键、点击别处时隐藏、保留上次搜索（默认 5 分钟）、窗口大小、结果条数、首页常用项、应用图标、菜单栏图标、默认搜索引擎、中文字体、开机自启（打包成 .app 后可用） |
| 外观 | 主题（13 个 + 跟随系统）、强调色、设置窗口字号、搜索窗口不透明度 |
| 快捷键 | 唤起 / AI 对话 / 翻译选中文本 / 听写 / 截图识别 / 截图翻译，点「录制」直接按组合键；窗口管理快捷键开关 |
| 快捷链接 | 添加 / 修改 / 排序快捷链接，从模板添加，「试一下」 |
| 别名与置顶 | 搜索并添加任意应用、命令、链接、片段，设置别名、置顶、全局快捷键 |
| AI 模型 | 添加 / 删除 / 排序模型（内置 DeepSeek、通义、Kimi、智谱、豆包、硅基流动、OpenRouter、OpenAI、Ollama、LM Studio 模板），填写接口地址、API Key、模型名，**一键存到钥匙串**，**测试连接**，设为默认；系统提示词、对话轮数、代理、超时 |
| AI 命令 | 新建 / 修改 AI 命令的名称、提示词、使用的模型 |
| 翻译 · OCR · 听写 | 翻译用的模型、目标语言、自动翻译；截图识别的语言、自动复制、屏幕录制权限；听写语言、仅本地识别、停顿时长；权限入口 |
| 文本片段 | 自动展开开关和权限状态；新建 / 修改 / 删除片段 |
| 脚本命令 | 脚本目录、新建脚本、已加载的脚本和加载失败的原因 |
| 剪贴板 / 文件搜索 / 运行命令 | 对应功能的全部选项 |
| 高级 | 配置文件位置、打开数据文件夹、重新扫描应用、各项系统权限入口、恢复默认设置 |

**保留上次搜索**：关闭窗口后（打开了文件、点了别处都算），默认 5 分钟内再唤起会恢复上次输入的内容、结果和选中项，文字是全选的，直接输入就替换成新的搜索，Esc 清空。可以改成 1 分钟 ~ 1 小时、一直保留或不保留。

设置窗口里：`Cmd+S` 保存，`Esc` 关闭（有未保存的修改时会提醒）。设置窗口不会置顶，方便切到浏览器复制 API Key。

仍然可以直接编辑 JSON 配置文件（设置 → 高级 →「打开配置文件」），但改完要重启 RayCN。

## 文件搜索的细节

| 输入 | 作用 |
|---|---|
| 直接输入 `简历` | 应用、命令下面显示最匹配的几个文件（设置里可以改数量或关掉），回车「文件」标题可以查看全部 |
| `f 简历` / `找 简历` | 只搜文件，默认按修改时间排序，`Tab` 切换为相关度 |
| `f jl`、`f jianli` | 拼音首字母 / 全拼匹配中文文件名 |
| `f 报告 .pdf`、`f .dmg` | 按扩展名筛选（可以只写扩展名） |
| `f #图片`、`f 合同 #文档` | 按类型筛选：`#图片 #视频 #音频 #文档 #压缩包 #代码 #文件夹 #应用`；只写类型 = 最近修改的这类文件 |
| `f 项目 方案` | 多个关键词：都在文件名里，或者一部分在所在文件夹的名字里 |
| `fc 报销 发票` | 按文件内容全文搜索（Spotlight） |

在文件结果上：`回车` 打开，`Cmd+回车` 在访达中显示，`Cmd+Y` 快速预览（和访达里按空格一样，预览窗口会出现在最前面，按空格或 Esc 关闭），`Shift+Cmd+C` 复制路径。

**文件索引**
- 第一次启动会在后台扫描个人文件夹（使用后台 I/O 优先级，不影响前台应用），文件多的话需要一两分钟；这期间先用 Spotlight 搜索
- 之后通过 FSEvents 实时更新：新建、删除、改名的文件马上能搜到
- 索引缓存在 `~/Library/Caches/raycast-cn/file_index.tsv`，下次启动立即可用，然后在后台再扫描一遍补上 RayCN 没运行期间的变化；每 12 小时自动重新扫描一次
- 跳过：隐藏文件和文件夹、`~/Library`、`node_modules`、`target`、`Pods`、`DerivedData`、`__pycache__`、`venv` 等，以及应用包内部；**iCloud 云盘**和 `~/Library/CloudStorage`（Dropbox、OneDrive 等）会单独加入
- 设置 →「文件搜索」：开关索引、查看状态、立即重建、添加索引目录（如移动硬盘）、排除目录（目录名如 `dist`，或路径如 `~/Movies`）
- 缩略图由系统的 Quick Look 生成（PDF 第一页、图片、视频画面等），缓存在 `~/Library/Caches/raycast-cn/icons/`
- Spotlight 仍然会一起搜，用来找到索引范围以外的文件（外接硬盘、其他目录等）


### 网络盘和其他磁盘

- **自动加入网络盘**（默认开）：`/Volumes` 下的 SMB、NFS、AFP、WebDAV 网络盘挂上后自动加入索引，每个盘单独一个线程扫描，断线卡住也不影响本机文件的搜索。
- **断开后隐藏**：网络盘断开、外接硬盘拔掉后，它的结果先隐藏（缓存保留），重新挂上马上能搜到，然后在后台重新扫描一遍。
- **定时重新扫描**（默认 30 分钟）：网络盘上别人或别的电脑改的文件不会实时通知本机，靠定时扫描补上；可以改成 10 分钟 ~ 3 小时，或者只在挂上时扫描。
- **不进入挂载点**（默认）：索引目录里挂载的其他磁盘（例如挂在个人文件夹里的 `~/Kiri`）不会被一起索引；打开「进入挂载点」后会把它们当成单独的根目录索引。想只索引某一个，把它加到「索引的目录」里。
- 挂载情况每 3 秒读一次内核的挂载表（不访问网络，断线时不会卡住）；设置 →「文件搜索」里能看到每个网络盘的状态。
- `fc` 全文搜索依赖 Spotlight，对网络盘无效。

## 网络代理

AI、翻译、汇率都用同一个代理设置（设置 → AI 模型 →「网络代理」）：

- **留空（默认）**：自动使用代理——先看环境变量 `HTTPS_PROXY` / `ALL_PROXY` / `HTTP_PROXY`，再看 **macOS 系统代理**（Clash、Surge 等打开「设置为系统代理」时就会生效），都没有就直连
- 手动填：`http://127.0.0.1:7890` 或 `socks5://127.0.0.1:7891`
- 填 `direct`（或 `直连`）：不用代理
- 本地模型（localhost）始终直连
- 不支持 PAC 自动代理配置文件；用 PAC 模式的话请手动填代理地址
- 设置页里会显示当前实际用的是哪种方式

## 计算与换算的细节

- 汇率依次尝试 4 个免费数据源：open.er-api.com → jsDelivr（currency-api）→ currency-api.pages.dev → frankfurter.app，哪个能访问用哪个；本机缓存 12 小时（`rates.json`），失败后 1 分钟自动重试。只写一种货币时换算成**默认货币**（设置 → 通用 →「计算与换算」，默认人民币）
- 获取失败时结果里会显示每个数据源的具体原因，回车可以复制完整错误
- 时区支持 30 多个常用城市和国家的中文 / 英文名（北京、上海、香港、东京、首尔、新加坡、伦敦、巴黎、纽约、洛杉矶、旧金山、悉尼……），以及 UTC、PST、EST、JST
- 只写一个城市时：`下午3点 东京` = 东京的下午 3 点是本地几点；`下午3点 转 东京` = 本地下午 3 点是东京几点
- 单个英文字母的单位（`m`、`g`、`s`、`c`…）需要写目标单位（`10 m to ft`），避免搜索「3d」之类的应用时误触发
- 数据大小按 1024 换算

## 剪贴板历史的细节

- 文字、图片（截图、从浏览器复制的图片）、文件（在访达中复制的文件 / 文件夹，只记录路径）都会记录；可以在设置 →「剪贴板」里分别关掉图片和文件
- 图片保存为 PNG，放在 `~/Library/Application Support/raycast-cn/clipboard_images/`，相同的图片只存一份，删除记录或超过条数时自动清理
- 复制富文本（网页、Word）时通常同时带有文字和预览图，只记录文字
- 粘贴文件记录 = 把文件放回剪贴板，在访达里粘贴就是复制文件；文件已经被删掉的话会提示

## 快捷键

| 按键 | 作用 |
|---|---|
| `Option + Space` | 唤起 / 隐藏（可在配置中修改） |
| `↑ ↓` 或 `Ctrl+P / Ctrl+N` | 选择 |
| `回车` | 打开 / 执行 |
| `Cmd + 回车` | 在访达中显示；剪贴板记录仅复制不粘贴 |
| `Cmd + 1~9` | 直接执行第 N 项 |
| `Cmd + K` / 右键 | 动作面板：选中项目的更多操作 |
| `Cmd + ,` | 打开设置 |
| `Cmd + Shift + P` | 置顶 / 取消置顶选中的项目 |
| `Cmd + Shift + E` | 给选中的项目设置别名、快捷键 |
| `Cmd + Delete` | 在剪贴板历史里删除选中的记录 |
| `Esc` | 清空输入；输入为空时隐藏窗口 |

### 窗口管理全局快捷键（Ctrl + Option + …）

| 按键 | 布局 | 按键 | 布局 |
|---|---|---|---|
| `←` | 左半屏 | `U` | 左上角 |
| `→` | 右半屏 | `I` | 右上角 |
| `↑` | 上半屏 | `J` | 左下角 |
| `↓` | 下半屏 | `K` | 右下角 |
| `回车` | 最大化 | `D` / `F` / `G` | 左 / 中 / 右 三分之一 |
| `C` | 居中（保持大小） | `E` / `T` | 左 / 右 三分之二 |

不想要这些快捷键：配置里设 `"window_hotkeys": false`。

## 运行

需要 Rust 工具链（`rustup` 安装，1.80+）：

```bash
cd ~/Documents/raycast-cn
cargo run --release
```

首次编译要下载依赖，大约 1~3 分钟。启动后窗口居中显示，按 `Esc` 隐藏，按 `Option+Space` 唤起。

运行单元测试（计算器）：

```bash
cargo test
```

## 权限（第一次使用时设置）

| 功能 | 需要的权限 |
|---|---|
| 全局快捷键、应用搜索、计算器、文件搜索、剪贴板记录 | 不需要 |
| **听写** | 「麦克风」+「语音识别」（cargo run 时是终端的权限，打包后是 RayCN 的） |
| **翻译选中文本（Ctrl+Option+Y）** | 「辅助功能」（模拟 Cmd+C） |
| **文本片段自动展开** | 「输入监控」+「辅助功能」 |
| **窗口管理、剪贴板自动粘贴、插入片段** | 「系统设置 → 隐私与安全性 → **辅助功能**」中添加 RayCN。用 `cargo run` 运行时，要添加的是你用的终端（终端 / iTerm / VS Code），添加后重启终端 |
| 深色模式、清空废纸篓、推出磁盘、重启/关机、窗口管理 | 第一次用时会弹窗请求「自动化」权限（控制 System Events / 访达），点允许 |
| 锁定屏幕 | 「系统设置 → 锁定屏幕」中「关闭显示器后要求输入密码」设为「立即」 |

缺少辅助功能权限时，RayCN 会自动打开对应的设置页面。

## 打包为 .app（推荐日常使用）

```bash
bash scripts/bundle.sh
rm -rf /Applications/RayCN.app && cp -R target/RayCN.app /Applications/
```

然后在「系统设置 → 通用 → 登录项」中添加 RayCN，开机自启。

应用图标在 `assets/icon/`：`raycat_cn.png` 是原图，`AppIcon.png`（1024×1024，白色圆角底）用来打包，打包时用 `sips` + `iconutil` 生成各尺寸的 `AppIcon.icns`；没有 `iconutil` 时直接用现成的 `AppIcon.icns`。换图标只要替换 `AppIcon.png` 再重新打包；访达里图标没更新时执行 `killall Dock Finder`。打包后需要给 **RayCN.app** 授予辅助功能权限（重新打包后可能要先删掉再添加一次）。

## 用它替换 Spotlight 的 Cmd+Space

1. 系统设置 → 键盘 → 键盘快捷键 → 聚焦（Spotlight）→ 取消勾选「显示“聚焦”搜索」
2. 打开 RayCN 的配置文件（在 RayCN 中搜索「配置」），把 `hotkey` 改为 `"cmd+space"`
3. 重启 RayCN

## 配置文件

位置：`~/Library/Application Support/raycast-cn/config.json`（首次运行自动生成，新版本会自动补上新增字段）

```json
{
  "hotkey": "alt+space",
  "theme": "system",
  "theme_light": "light",
  "theme_dark": "dark",
  "accent_color": "",
  "font_scale": 1.0,
  "window_opacity": 0.98,
  "hide_on_blur": true,
  "width": 760.0,
  "height": 480.0,
  "max_results": 40,
  "default_engines": ["bd", "by", "so", "gg"],
  "font_path": null,
  "show_icons": true,
  "tray_icon": true,
  "clipboard_history": true,
  "clipboard_max": 200,
  "clipboard_paste": true,
  "clipboard_images": true,
  "clipboard_files": true,
  "currency_default": "CNY",
  "window_hotkeys": true,
  "file_sort": "modified",
  "file_max_results": 200,
  "file_fallback_scan": true,
  "file_roots": [],
  "file_index": true,
  "file_exclude": [],
  "file_in_main_search": true,
  "file_main_max": 5,
  "file_thumbnails": true,
  "home_recent": 5,
  "home_show_tips": true,
  "script_dirs": [],
  "quicklinks": [ { "name": "淘宝搜索", "keyword": "tb", "link": "https://s.taobao.com/search?q={query}" }, … ],
  "item_custom": [ { "id": "app:/Applications/WeChat.app", "title": "微信", "alias": "wx", "hotkey": "ctrl+alt+w", "pinned": true } ],
  "snippet_auto_expand": true,
  "ai_providers": [ … 见上文 … ],
  "ai_default": "DeepSeek",
  "ai_history_turns": 6,
  "ai_proxy": "",
  "ai_timeout_secs": 120,
  "ai_commands": [ … ],
  "translate_provider": "",
  "translate_to_native": "简体中文",
  "translate_to_foreign": "英语",
  "translate_live": true,
  "dictation_locale": "zh-CN",
  "dictation_on_device_only": true,
  "dictation_silence_secs": 2.5,
  "dictation_max_secs": 60,
  "ai_hotkey": "ctrl+alt+a",
  "translate_hotkey": "ctrl+alt+y",
  "dictation_hotkey": "ctrl+alt+v",
  "snippet_restore_clipboard": true,
  "shell": "",
  "shell_args": ["-l", "-c"],
  "shell_timeout_secs": 60,
  "terminal": "Terminal"
}
```

- `hotkey`：如 `alt+space`、`cmd+space`、`ctrl+alt+space`、`cmd+shift+k`
- `hide_on_blur`：点击其他地方时自动隐藏
- `default_engines`：结果末尾的兜底搜索引擎，按顺序显示，可填上表中任意前缀（如 `"bi"`、`"gh"`）
- `font_path`：中文字体路径，留空自动查找苹方 / 冬青黑体 / 华文黑体
- `show_icons`：显示应用图标
- `tray_icon`：显示菜单栏图标
- `clipboard_history` / `clipboard_max`：剪贴板历史开关、最多条数
- `clipboard_paste`：剪贴板历史中回车是否自动粘贴（关掉则只复制）
- `clipboard_images` / `clipboard_files`：是否记录图片 / 文件
- `currency_default`：汇率换算的默认货币
- `window_hotkeys`：窗口管理全局快捷键
- `file_sort`：文件搜索默认排序，`"modified"`（修改时间，新的在前）或 `"relevance"`（名称相关度）
- `file_max_results`：文件搜索最多显示多少条
- `file_fallback_scan`：除 Spotlight 外再直接扫描磁盘（找没被索引的文件，限时 2.5 秒）
- `file_roots`：索引 / 扫描的目录，如 `["~", "/Volumes/移动硬盘"]`，留空 = 个人文件夹
- `file_index`：自建文件索引；`file_exclude`：不索引的目录名或路径
- `file_in_main_search` / `file_main_max`：主搜索里是否显示文件、显示几个
- `file_thumbnails`：文件缩略图

- `home_recent`：输入框为空时，在使用方法下面显示几个常用项，`0` = 只显示使用方法
- `snippet_auto_expand`：文本片段自动展开
- `snippet_restore_clipboard`：插入片段后恢复原来的剪贴板文本
- `shell`：运行命令用的 shell，留空 = `$SHELL`（默认 `/bin/zsh`）
- `shell_args`：shell 参数，命令会放在最后
- `shell_timeout_secs`：命令超时秒数，`0` = 不限制
- `terminal`：Cmd+回车 使用的终端，`"Terminal"` 或 `"iTerm"`

文件搜索说明：按修改时间排序时，`~/Library`、隐藏目录、`node_modules` 等系统 / 缓存文件会排在普通文件之后（否则缓存文件总是「刚刚修改」）；iCloud 云盘和 Dropbox / OneDrive 等云盘文件按普通文件处理。

## 数据文件

| 文件 | 内容 |
|---|---|
| `~/Library/Application Support/raycast-cn/usage.json` | 使用频率 |
| `~/Library/Application Support/raycast-cn/snippets.json` | 文本片段 |
| `~/Library/Application Support/raycast-cn/scripts/` | 脚本命令（默认目录） |
| `~/Library/Application Support/raycast-cn/shell_history.json` | 命令历史（最近 100 条） |
| `~/Library/Application Support/raycast-cn/rates.json` | 汇率缓存 |
| `~/Library/Application Support/raycast-cn/clipboard_images/` | 剪贴板里的图片 |
| `~/Library/Application Support/raycast-cn/clipboard.json` | 剪贴板历史（**明文保存**，可以用「清空剪贴板历史」删除） |
| `~/Library/Caches/raycast-cn/icons/` | 应用图标、文件缩略图缓存，删掉会自动重新生成 |
| `~/Library/Caches/raycast-cn/file_index.tsv` | 文件索引缓存 |

剪贴板隐私：密码管理器（1Password、Bitwarden 等）标记为「隐藏 / 临时」的内容不会被记录。

## 项目结构

```
src/
├── main.rs       入口、窗口参数
├── app.rs        主界面、键盘交互、结果排序、全局快捷键
├── apps.rs       扫描 .app、读取中文本地化名称
├── icons.rs      提取应用图标（sips / qlmanage）并缓存
├── clipboard.rs  剪贴板历史
├── window.rs     窗口管理布局
├── settings.rs   设置窗口
├── theme.rs      主题：配色、跟随系统、强调色、字号
├── tray.rs       菜单栏图标与菜单
├── matcher.rs    拼音 / 首字母 / 模糊匹配
├── calc.rs       计算器（含单元测试）
├── convert.rs    单位、汇率、时区、日期、进制、百分比换算
├── emoji.rs      Emoji 搜索（数据：assets/emoji.tsv，来自 Unicode CLDR）
├── web.rs        网页搜索、网址识别
├── files.rs      文件搜索（索引 + Spotlight + 磁盘扫描）
├── file_index.rs 自建文件索引：扫描、拼音、FSEvents 实时更新、缓存
├── shell.rs      运行命令、命令历史、在终端中运行
├── ai.rs         大模型：OpenAI 兼容接口、流式输出、对话、AI 命令
├── dictation.rs  听写：调用 raycn-dictate、系统听写
├── snippets.rs   文本片段：存储、占位符、插入
├── keytap.rs     全局键盘监听（自动展开）、模拟按键
├── commands.rs   系统命令、窗口命令
├── custom.rs     快捷链接、别名、置顶、自定义快捷键
├── panel.rs      动作面板（Cmd+K）
├── scripts.rs    脚本命令（兼容 Raycast Script Commands）
├── fonts.rs      加载系统中文字体
├── platform.rs   NSApplication / NSScreen / NSPasteboard、辅助功能检测、执行命令、彩色 Emoji 渲染
├── net.rs        网络请求：自动使用系统代理、错误说明
├── config.rs     配置文件
├── usage.rs      使用频率
└── model.rs      数据结构
helpers/
├── dictate.swift        听写组件（macOS Speech 框架，本地识别）
└── dictate-Info.plist   听写组件的权限说明（编译时嵌入）
build.rs                 编译听写组件
```

## 技术栈

`eframe/egui`（纯 Rust GUI）· `global-hotkey` · `tray-icon` · `notify`（FSEvents）· `pinyin` · `fuzzy-matcher` · `plist` · `image` · `arboard` · `objc2`

## 常见问题

- **图标第一次显示得慢**：首次启动会在后台为所有应用生成图标缓存（几秒到十几秒），之后秒开。
- **窗口管理没反应**：检查辅助功能权限；部分应用（如某些全屏游戏、系统设置的某些面板）不允许调整窗口大小。
- **快捷键冲突**：底栏会提示注册失败的快捷键，改配置或关掉 `window_hotkeys`。
