# AivoRelay
[![Hits](https://hits.sh/github.com/MaxITService/AIVORelay.svg?style=flat)](https://hits.sh/github.com/MaxITService/AIVORelay/)

![large_logo](../../Promo/large_logo.jpg)
AI Voice Relay

**[English README](../../README.md)**

![AivoRelay 主窗口](../../Promo/Main_window.png)

> 🎙️ 面向 Windows 的 AI 语音转文字工具，内置多种智能集成  
> 基于 [cjpais/Handy](https://github.com/cjpais/Handy) 的分支版本，新增大量实用功能

> ## 📥 **[下载 AivoRelay](https://github.com/MaxITService/AIVORelay/releases/latest)** — 获取最新版本！

> 🛒 **[Microsoft Store 版本](https://apps.microsoft.com/detail/9ppfkfh2zn1l)** — 官方 Microsoft Store 商店页面。商店版本的发布频率可能低于 GitHub 上的桌面版本，但安装时无需管理员权限，且由 Microsoft 签名并在发布前经过 Microsoft 审核验证。

## ✨ 核心功能

### 将光标置于任意位置，按下快捷键，开口说话，文字即刻呈现在光标处！

当然，基础语音转文字及上游项目的全部能力都完整保留：支持丰富的云端与本地模型、自动识别语言等。
如果使用本地语音转文字模型，软件完全在本地免费运行，不会向外部发送任何数据；如果使用云端模型，数据则会发送至对应的云端服务。
在语音转文字模型生成文本之后，还可以通过 LLM 模型进行后处理（通过 API 调用你指定的服务器）。
此外还支持多种文本处理方式，例如正则表达式替换以及其他轻量级后处理功能。
软件还提供一系列按需启用的扩展功能：将内容直接发送至 ChatGPT、通过语音运行命令、将音频文件转为文字、将电脑播放的声音实时转录为文字等。软件功能全面且有一定复杂度，但你可以只启用自己需要的部分，让使用体验保持简洁。

### 🎙️ GPT-6.3 Astra 语音转文字

使用 OpenAI 的 GPT-6.3 Astra 进行语音听写。该模型原生处理音频输入，即便极轻的低语也能准确捕捉，对各类口音同样表现出色。可通过 Codex 应用登录 ChatGPT 账号使用，或使用 OpenAI API 密钥、OpenRouter 接入；支持可选的快速模式（Fast mode）以及按配置方案独立设置提示词（支持 `${language}`、`${custom_words}` 和 `${current_app}` 变量）。Gemini 4 Neon 和 Gemini Helium 同样是音频模型，并共用该系统提示词：可通过 `agy` CLI 使用 Antigravity 账号登录（无需 API 密钥；可选备用切换到您的 Google、Vertex AI、Vercel AI Gateway 和 OpenRouter 密钥），或直接使用这些密钥（Vertex AI 未经测试；Vercel 需购买额度），转录已完成的录音和不超过 7 分钟的文件（不支持实时文字、翻译、时间戳和说话人标注）。

**设置入口：** 模型（Models）

### 🎚️ 转录配置方案（Transcription Profiles）

使用专用快捷键在语言、提示词与 LLM 后处理预设之间快速切换：既可循环切换当前启用的配置方案，也可以为每个配置方案分配独立快捷键！

#### 什么是配置方案？

配置方案（Profile）允许你创建多套不同的转录配置并即时切换，非常适合以下场景：

- **多语言用户** — 在英语、俄语、芬兰语等语言之间随时切换
- **不同使用场景** — 一套配置方案用于日常听写，另一套用于编写代码注释
- **应用感知工作流** — 当你在匹配的可执行文件、窗口标题或安装路径中按下主转录快捷键时，自动切换为对应配置方案
- **翻译工作流** — 用一种语言口述，直接输出另一种语言的文本，还可跟随 Windows 系统语言自动切换！
- **任意你设想的用法！** — 真的，你可以组合出数不清的实用玩法！

#### 配置方案设置

![配置方案设置](../../Promo/profiles.png)

在配置方案列表下方启用 **为不同应用使用不同配置方案（Different applications to use different profiles）**，即可为每个自定义配置方案绑定自动应用匹配规则（例如 `code.exe`、`title:Microsoft Teams` 或 `path:*\Microsoft Office\*`）。关闭该功能时，后台开销为零（惰性加载）。启用后，还可以在录音浮窗中直接显示当前检测到的应用小标签。规则仅在按下主转录快捷键开始录音时进行匹配；直接按下某个配置方案的专属快捷键始终使用该指定方案，未匹配到任何规则的应用则继续使用你当前手动选中的配置方案。

#### 覆盖全局 LLM 后处理设置

每个配置方案都可以独立覆盖全局 LLM 后处理设置：

- **启用 / 禁用** — 按配置方案单独开关 LLM 后处理
- **自定义提示词** — 使用不同于全局设置的提示词
- **自定义模型** — 按配置方案指定不同的 LLM 模型

**示例：** 创建一个“芬兰语翻译”配置方案，将任意语言的语音输入通过 LLM 直接转换为芬兰语文本输出。
#### `${output}` 变量

编写 LLM 提示词时，使用 `${output}` 作为转录文本的占位符：

```
Translate this to Finnish: ${output}
```

**工作流程：**

1. 你说出 → "Hello, how are you?"
2. 语音转文字转录为 → "Hello, how are you?"
3. `${output}` 被替换为 → "Translate this to Finnish: Hello, how are you?"
4. LLM 处理输出 → "Hei, mitä kuuluu?"

#### 快捷键

可为以下操作绑定组合键：

| 快捷键 | 操作 |
| --- | --- |
| **主转录（Main Transcribe）** | 自动匹配当前应用规则，未匹配时回退至当前激活的配置方案 |
| **循环切换配置方案（Cycle Profile）** | 按顺序切换到下一个启用的配置方案 |
| **各配置方案专属快捷键（Per-Profile Shortcuts）** | 如果不想循环切换而是同时随用随调，可为每个配置方案单独指定快捷键 |


#### 默认配置方案（Default Profile）

“默认配置方案”使用全局设置（语音 / 麦克风，即 Speech / Mic）。它不可被删除，但可以自定义或设为当前激活方案。

**设置入口：** 转录配置方案（Transcription Profiles）


### 🔊 文字转语音（软件也支持朗读与配音！）

**朗读文本，或将整篇文档转换为 MP3、Opus 或 WAV 音频文件。** AivoRelay 可在绝大多数 Windows 应用中朗读剪贴板内容或选中文字，也可使用云端音色、Windows 系统音色或可选的本地模型将 `.txt` 和 `.md` 文档转换为音频。云端服务会接收提交的文本并按各自定价收费；Windows 音色与本地模型则完全在本地设备上进行合成。

开始使用前无需逐一理解所有参数。AivoRelay 为每个文字转语音（TTS）服务提供商都内置了现成预设，首次在任一 TTS 页面选择服务提供商时会自动加载推荐预设。

两个 TTS 页面中均可展开折叠的音色库（Voice Gallery），内含可直接本地试听的 Opus 音频示例，并附带对应的服务提供商、模型、音色和合成参数。应用某张卡片即可原样恢复该音色配置，不会更改当前选择的输出格式，试听也不会消耗 API 额度。

#### 朗读选中文字（Speak selected text）

1. 在侧边栏打开 **朗读选中文字（Speak selected text）**。
2. 选择服务提供商。首次选择时会自动加载推荐预设，之后也可随时更换其他预设。
3. 如所选云端服务提供商需要，请填写 API 密钥。Windows 系统音色与非官方 Microsoft Read Aloud 集成无需密钥；本地模型安装完成后完全在本地设备合成。
4. 在 **操作（Actions）** 下分配一个快捷键，其余设置保持默认即可。
5. 在支持的应用中选中文字并按下快捷键，即可开始朗读。

#### 文本文件转 MP3、Opus 或 WAV

在侧边栏打开 **文本转 MP3（Text file to mp3）**，即可转换单个或多个 `.txt` / `.md` 文档、扫描文件夹（可选包含子文件夹），或配置监控文件夹实现自动转换。长文档会在自然语义边界处自动分段处理，中断的任务可从已保存进度恢复。可选的 AI 清理功能可能会将文本发送至已配置的 LLM 并产生相应服务提供商费用。已存在的输出文件绝不会被覆盖。

可选服务包括 Soniox、Deepgram、OpenAI、OpenAI 兼容自定义服务器、Murf AI（Falcon 2.1 与 Gen2）、ElevenLabs（Eleven v3 与 Multilingual v2）、Cartesia Sonic 3.6、Windows 已安装音色、非官方 Microsoft Read Aloud 集成，以及可选的本地 Qwen 或 Kokoro 模型。文件转换与实时朗读各自保留独立的当前设置，同时共享已保存的预设。


### 📺 实时预览（Live Preview，按需启用）

在独立、可自定义、始终置顶的窗口中实时查看转录文本。

- **实时流式显示** — 说话的同时实时查看临时结果与最终结果。
- **高度可定制** — 可调整透明度、颜色、主题和窗口位置。
- **智能定位** — 可跟随鼠标光标移动，或固定在屏幕某个角落。
- **快捷键控制** — 可分配快捷键切换显示状态或触发相关操作。

**设置入口：** 用户界面 → 实时预览（User Interface → Live Preview）
![实时预览](../../Promo/preview_window.png)

### 🔴 Soniox 实时转录

实时流式语音转文字——边说边看到文字即时浮现！

![Soniox 实时转录](../../Promo/soniox-api.gif)

- **实时流式传输** — 说话过程中文字即时出现
- **语言提示** — 指定预期语言以辅助识别  

**设置入口：** 模型（Models）

### 🌐 Deepgram 实时转录支持

使用 Deepgram 进行高速云端转录，包括实时语音转文字。

- **常规或实时均可** — 同时适用于标准录音与实时转录
- **灵活调优** — 可按需在速度与准确率之间调节参数
- **说话人分离** — 在音频文件转录中可区分并标注不同说话人

**设置入口：** 模型（Models）

### 🎧 ElevenLabs Scribe v3 Live（语音转文字）

使用 ElevenLabs 进行实时听写与实时监听（Live Monitor）。

- **实时流式传输** — 通过 WebSocket 传输临时与最终识别结果（`scribe_v3_live`）
- **实时监听说话人分离** — 在实时监听中即时区分不同说话人
- **音频文件与录音转录** — 已完成的录音和文件转录使用 `scribe_v3`，支持面向纯文本、SRT 和 VTT 的词级时间戳
- **自定义词汇（Custom Words）** — 在实时转录、录音与文件转录中作为关键词（keyterms）发送（最多 100 个词条）；录音或文件转录完成后也会在本地再次应用
- **转录选项** — 可选开关：去除语气词、将数字写作阿拉伯数字、标注如（笑声）等声音事件，以及请求 ElevenLabs 不保留你的数据（零保留 Zero Retention，仅限 Enterprise 套餐）
- **独立的语音转文字密钥** — 与你的 ElevenLabs 文字转语音 API 密钥分开存储

**设置入口：** 模型（Models）

### 🤖 AI 替换选中内容（AI Replace Selection）

语音驱动的文本编辑——选中文字，说出指令，立即获得 AI 改写后的结果。

- 选中代码 → 说“加上错误处理” → 优化后的代码直接替换选中内容
- 选中段落 → 说“精简一下” → 输出更凝练的版本
- 空白输入框 + “无选区”模式 → 说“写一封问候邮件” → 直接生成文本
- 适用于任意 Windows 应用程序

![AI 替换](../../Promo/ai-replace.gif)

在上方演示中，我先让 AI 解一道数学题，随后再让它把文本翻译成芬兰语。

**设置入口：** AI 替换（AI Replace）

### 🎙️ 自动选择首选麦克风

如果你经常插拔不同的耳机、USB 麦克风或扩展坞，可以为某个首选麦克风设置最高优先级，只要该设备接入就优先使用。这在 Windows 远程桌面场景下也非常实用——远程重定向的麦克风往往以不同名称出现（通常是 **Remote Audio**），而不是你平时使用的本地麦克风名称。

AivoRelay 会在每次录音前检查可用输入设备：当匹配的首选麦克风存在时自动切换过去，设备断开后自动回退到你上一次手动选择的麦克风。

可设置不区分大小写的麦克风名称掩码，例如 `Remote Audio`（也支持通配符 `*` 和 `?`）。检测仅在开始录音时执行，不会在后台轮询设备。

![自动选择麦克风](../../Promo/aivorelay_AutoMicSelection.png)

**设置入口：** 音频处理 → 自动选择麦克风（Audio Processing → Automatic Microphone Selection）

### 📤 发送至 ChatGPT / Claude（浏览器连接器）

通过 [AivoRelay Connector](https://github.com/MaxITService/AivoRelay-relay) 浏览器扩展搭建语音到 AI 的直连桥梁——无需手动复制粘贴，即可将语音转录文本、选中文字与屏幕截图直接发送到网页版 AI 对话（ChatGPT、Claude、Perplexity、Gemini、Grok 等）。

- **应用内一键导出安装** — 可直接在 AivoRelay 内解压并导出浏览器扩展。
- **自动生成密码** — 软件自动创建并管理连接器密码。
- **支持 CORS 的本地桥接** — 内置本地 Web 服务器，通过 `http://127.0.0.1:38243`（端口可配置）安全通信。
- **内置截图功能** — 原生区域截图浮窗（无需第三方工具），也兼容 ShareX 等外部工具。

![工作原理](../../Promo/How_it_works.png)

| 模式 | 输入 | AI 对话收到的内容 |
| --- | --- | --- |
| **仅语音** | 口述你的问题 | 转录后的问题文本 |
| **语音 + 选中文字** | 口述 + 选中的文字 | 带上下文的问题 |
| **语音 + 截图** | 口述 + 屏幕截图 | 带图片的问题 |

**示例：**

- 说“什么是递归” → AI 对话收到你的问题
- 选中报错日志，说“为什么这里失败了” → AI 对话收到问题 + 报错日志
- 截取图表，说“解释一下这张图” → AI 对话收到问题 + 截图

#### 扩展安装步骤

1. 在设置中打开 **浏览器连接器（Browser Connector）** —— 启用连接器并导出内置扩展（系统会自动生成安全密码）。
2. 在 Chrome、Edge、Brave 或其他 Chromium 内核浏览器中加载 [AivoRelay Connector](https://github.com/MaxITService/AivoRelay-relay) 扩展（打开 `chrome://extensions` → 开启 *开发者模式* → 点击 *加载已解压的扩展程序*）。
3. 在浏览器标签页中打开 ChatGPT、Claude、Perplexity 或其他受支持的 AI 对话页面。
4. 点击浏览器工具栏中的扩展图标 → 点击 **“Bind to this tab”（绑定到此标签页）**（连接到 `http://127.0.0.1:38243`）。
5. 在 **操作（Actions）** 下配置所需快捷键，即可将语音、选中文字或截图直接发送到当前绑定的标签页！

**设置入口：** 浏览器连接器（Browser Connector）

### 📺 实时监听（Live Monitor）

捕获电脑扬声器（环回音频 / Loopback）、麦克风或两者的实时音频，直接在 AivoRelay 内部流式显示实时转录结果，不会向其他应用输入文字。搭配兼容的云端服务提供商（Gemini Live、Soniox、Deepgram、ElevenLabs Scribe v3 Live）时支持说话人分离。

![实时监听](../../Promo/live-sound-transcription.png)

**设置入口：** 实时监听（Live Monitor）

### 📁 音频文件转录（支持兼容 API 的说话人分离）

拖放音频文件即可生成转录文本。

- 支持 WAV、MP3、OGG、M4A、FLAC、WebM 音频和 MP4、MKV、MOV、M4V 视频（仅提取音轨）
- 支持输出纯文本、SRT（字幕）或 VTT（Reson8 仅支持纯文本）
- 可使用本地或云端模型（包括 Gemini、Soniox、Deepgram、ElevenLabs、Reson8）
- Deepgram 可在多人录音中区分并标注不同说话人

**设置入口：** 转录文件（Transcribe File）

### ✏️ 文本替换（Text Replacement）

自动修正转录错误并应用格式化规则。

| 功能 | 说明 |
| --- | --- |
| **查找与替换** | 简单文本替换，支持特殊字符（`\n`、`\t`） |
| **不区分大小写** | 开启后将“Hello”和“hello”视为同一匹配项 |
| **正则表达式** | 高级模式匹配，支持捕获组（`$1`、`$2`） |

**示例：**

- 修正拼写错误：`teh` → `the`
- 去除重复词：`\b(\w+)\s+\1\b` → `$1`（正则）
- 增加段落空行：`.\n` → `.\n\n`

替换规则在 LLM 后处理之后执行，让你对最终输出拥有绝对控制权！

**设置入口：** 文本替换（Text Replacement）

### 🔠 自定义词汇（模糊匹配）

利用模糊 n-gram 匹配，自动合并并纠正语音转文字拆分或误识的复杂术语（例如将 "Chat G P T" 自动修正为 "ChatGPT"）。

**设置入口：** 文本替换 → 自定义词汇（Text Replacement → Custom Words）

### 🧹 语音清理与智能提示词

自动过滤转录中的语气词和口吃停顿。还可在 LLM 提示词模板中使用 `${current_app}` 和 `${time_local}` 等动态上下文变量！

### 🔠 手动编辑后智能取消首字母大写

避免手动修改句子后继续口述时出现多余的首字母大写。

![智能取消首字母大写](../../Promo/Backspace-handling.png)

AivoRelay 会被动监听你的“编辑键”（默认为 **Backspace**）。当你按下该键修改转录内容并继续说话时，下一段插入的文本会自动以**小写**字母开头，防止系统在句中误将其当成新句子而自动大写首字母。

- **非阻塞监听** — 采用被动监听机制，不影响编辑键的正常使用。
- **单次触发** — 修正后仅生效一次，随后自动重置。
- **超时可配置** — 可自定义编辑后“续说”窗口的有效时长。
- **支持实时模式** — 与 Soniox 实时转录及常规模式无缝配合。

**设置入口：** 文本替换 → 手动编辑后取消首字母大写（Text Replacement → Decapitalize After Manual Edit）

### ☁️ 云端语音转文字选项

可选用 GPT-6.3 Astra、Gemini 4 Neon、Gemini Helium、Gemini 3.5 Transcribe、Gemini Live（通过 Google Direct 或 Vercel）、Soniox、Deepgram、ElevenLabs Scribe v3 Live、Reson8（Rumble-2）、Groq 或其他 OpenAI 兼容 API——也可以继续使用本地 Whisper，完全由你决定！

- 借助 Gemini Live、Soniox、Deepgram、ElevenLabs 和 Reson8 实现高速云端流式转录
- 没有独立显卡？使用高速云端 API
- 拥有高性能显卡？本地运行，隐私可控
- 随时在不同服务提供商之间自由切换

**设置入口：** 模型（Models）

---
### 🗣️ 语音命令中心（危险！请勿使用）

通过语音执行 PowerShell 脚本。可运行预先编写的脚本……或让 LLM 现场生成脚本（执行前会弹出确认对话框，你可以随时取消）

- 说“lock computer” → 锁定 Windows
- 说“open notepad” → 打开记事本
- **相对安全：** 运行前始终弹出确认框
- **智能生成：** 若无匹配命令，可由 AI 现场生成脚本（例如“打开 Chrome 并访问 YouTube”）

**设置入口：** 语音命令（Voice Commands）

## 🚀 快速开始

1. 前往 [Releases](https://github.com/MaxITService/AIVORelay/releases) 下载安装包
2. 安装并运行 AivoRelay
3. 按下 `Ctrl+F8` —— 按住说话，松开即可开始转录！

---

## 📋 平台说明

关于 Linux 输入与快捷键故障排查，请参阅 [Ubuntu GNOME Wayland 指南](../troubleshooting/ubuntu-26-04-gnome-wayland/README.md)，其中介绍了输入权限、ydotool 以及本分支的快捷键设置。

若希望在使用 AppImage 时启用原生 Wayland，请通过以下命令启动：
`AIVORELAY_GDK_BACKEND=wayland ./AivoRelay.AppImage`（请将文件名替换为你实际下载的 AppImage 文件名）。其启动器默认强制使用 X11，因此仅设置 `GDK_BACKEND` 无法覆盖该行为。

## 本扩展分支仅在 Windows 平台上构建并测试。如果你需要其他平台，可以使用上游的 Handy，但不包含本分支的新增功能。

## 🔧 上游应用“Handy”的原有功能

上游 Handy 的全部原有功能均完整保留：

- 支持多种尺寸模型的本地 Whisper 转录
- 语音活动检测（VAD）
- 全局键盘快捷键（双引擎：注重性能的 Tauri 引擎，以及支持 CapsLock/NumLock 的 rdev 引擎——详见调试设置）
- 按住说话（Push-to-talk）模式
- LLM 后处理
- 转录历史记录

---

## 📄 许可证

MIT 许可证 — 不提供任何担保（NO WARRANTIES）。

内置及可选运行时组件清单详见 [第三方许可证](../../THIRD_PARTY_LICENSES.md)。

---

## 🎙️ 录音控制命令行（Recording Control CLI）

在 AivoRelay 已运行的情况下，可再次调用同一个可执行文件来控制听写，而无需打开或聚焦其设置窗口：

```powershell
AivoRelay.exe recording start
AivoRelay.exe recording start --post-process
AivoRelay.exe recording stop
AivoRelay.exe recording toggle
AivoRelay.exe recording toggle --post-process
AivoRelay.exe recording cancel
AivoRelay.exe transcript clipboard
AivoRelay.exe transcript paste
AivoRelay.exe transcript paste --method ctrl_shift_v
```

重复执行 `start` 和 `stop` 是安全的：正在录音时执行 `start` 或空闲时执行 `stop` 均不产生任何操作。`start` 使用当前手动选择的转录配置方案；`stop` 会保留当前活动录音的配置方案、设置与输出模式（包括通过配置方案快捷键启动的录音）。在麦克风启动/清理期间，或正在处理转录时，`start`/`stop`/`toggle` 均不执行操作——除非高级设置中的 **排队下一次录音（Queue Next Recording）** 已开启：此时 `start` 会将下一次录音加入队列，`stop` 会取消排队，`toggle` 则在排队与取消之间切换。`cancel` 使用软件原有的取消机制。

`transcript` 相关命令使用历史记录（History）中保留的最新一条已完成听写结果，优先取其后处理文本，并跳过空结果。`paste` 使用已保存的剪贴板与自动提交设置。`--method` 仅覆盖本次调用的粘贴方式；支持的方法包括 `ctrl_v`、`ctrl_shift_v`、`shift_insert`、`direct` 和 `none`（同时接受连字符拼写）。

原有的 `--toggle-transcription`、`--toggle-post-process` 和 `--cancel` 参数仍然可用。当 AivoRelay 正在运行时，命令会被转发至运行中的实例，调用进程在发送完成后即退出，不等待执行回执。`recording start`、`recording toggle` 及旧版切换参数在启动 AivoRelay 后也会自动开始录音；其他命令在无实例运行时仅启动应用。结构化的 `recording` 与 `transcript` 命令不支持 `--json`。

## ⌨️ 文件转换命令行（File Conversion CLI）

AivoRelay 在当前终端中提供与应用内一致的两套文件转换工作流：

- [音频文件 → 文本或 Markdown](../../CLI-SPEECH-TO-TEXT.md)
- [文本或 Markdown → MP3、Opus 或 WAV（文字转语音文件转换 CLI）](../../CLI-TEXT-TO-SPEECH.md)

服务提供商凭据及详细转换行为仍在应用内对应的设置页面中进行配置。

---

## 我的其他项目

- [OneClickPrompts](https://github.com/MaxITService/OneClickPrompts) — 适用于 AI 对话的可复用提示词按钮。
- [Mouse & Key Studio](https://github.com/MaxITService/MouseKeyStudio) — Windows 下的罗技设备设置、按键重映射与宏工具。
- [Console2Ai](https://github.com/MaxITService/Console2Ai) — 将 PowerShell 缓冲区内容发送给 AI。
- [AI for Complete Beginners](https://medium.com/@maxim.fomins/ai-for-complete-beginners-guide-llms-f19c4b8a8a79) — 面向零基础新手的 LLM 入门指南。
- [Ping-Plotter](https://github.com/MaxITService/Ping-Plotter-PS51) — PowerShell 编写的 Ping 延迟绘图脚本。
- [Maxidian](https://github.com/MaxITService/Maxidian) — 单文件离线、兼容 Obsidian 的浏览器端 Markdown 编辑器（即将推出）。
