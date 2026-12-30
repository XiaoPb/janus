"""Render Janus promotional images from reviewed native UI captures.

Install Pillow and pass a directory of approved, non-sensitive real screenshots.
Capture names: <feature>.png or .jpg; optional English captures use <feature>-en.
Existing output files are overwritten only after all required inputs validate.
"""
from __future__ import annotations

import argparse
from pathlib import Path
from PIL import Image, ImageDraw, ImageFilter, ImageFont, ImageOps

ROOT = Path(__file__).resolve().parents[1]
FEATURES = {
    "home": (("主页", "一个工作区", "最近使用、连接与快捷入口"), ("Home", "One workspace", "Recent items, connections and shortcuts")),
    "uart": (("串口", "看清每次收发", "文本、HEX、记录与搜索"), ("Serial", "Inspect every exchange", "Text, HEX, recording and search")),
    "terminal": (("VT100", "交互式终端", "等宽屏幕、ANSI 颜色与控制字符"), ("VT100", "Interactive terminal", "Monospace, ANSI colors and control codes")),
    "ble": (("蓝牙 BLE", "发现附近设备", "GATT 服务、特征与通知"), ("Bluetooth LE", "Discover nearby devices", "GATT services, characteristics and notifications")),
    "tcp": (("TCP", "客户端与服务端", "连接管理、收发和独立会话"), ("TCP", "Client and server", "Connections, traffic and independent sessions")),
    "mqtt": (("MQTT", "订阅、发布与预览", "MQTT 3.1.1 / 5.0"), ("MQTT", "Subscribe and publish", "MQTT 3.1.1 / 5.0")),
    "protocols": (("设备协议", "从字节到数据", "协议绑定、解析与记录"), ("Protocols", "From bytes to data", "Bind, decode, inspect and record")),
    "waveform": (("绘图", "分析多通道波形", "CSV / 实时数据、缩放与分析"), ("Waveforms", "Analyze multiple traces", "CSV and live data, zoom and analysis")),
    "automation": (("自动化", "复用测试流程", "定时、序列、自动回复"), ("Automation", "Repeat test workflows", "Timers, sequences and auto-replies")),
    "lua": (("Lua", "编写设备脚本", "多设备、收发与协议 API"), ("Lua", "Script device workflows", "Multiple devices, I/O and protocol APIs")),
    "mcp": (("本机 MCP", "按授权接入 AI", "回环监听、能力权限、工具参考"), ("Local MCP", "Connect AI clients", "Loopback, permission scopes and tools")),
    "ota_goodix": (("Goodix OTA", "准备固件升级", "核对设备、固件与升级参数"), ("Goodix OTA", "Prepare firmware", "Check the device, file and settings")),
    "ota_smp": (("SMP / MCUmgr", "准备设备升级", "连接、文件校验与升级流程"), ("SMP / MCUmgr", "Prepare an update", "Connection, package checks and workflow")),
    "factory": (("离线产测", "核对测试结果", "GH3220 结果与判定"), ("Offline rehearsal", "Inspect test results", "GH3220 results and decisions")),
    "toolbox": (("工具箱", "常用调试工具", "编码、转换、计算与计时"), ("Toolbox", "Everyday debug tools", "Encoding, converters, calculators and timing")),
    "settings": (("外观设置", "自定义工作区", "整窗背景、材质与组件透明度"), ("Appearance", "Customize the workspace", "Full-window artwork, material and opacity")),
    "privacy": (("隐私说明", "由你掌握数据", "本地数据、权限与隐私政策"), ("Privacy", "Keep data in your hands", "Local data, permissions and privacy policy")),
    "help": (("帮助", "随时查阅操作", "双语指南与设备 API 参考"), ("Help", "Find guidance quickly", "Bilingual guides and device API references")),
    "rfc2217": (("RFC 2217", "远程串口参数", "本地端口与网络转发"), ("RFC 2217", "Remote serial control", "Local port and network forwarding")),
    "updates": (("关于与更新", "版本与更新", "发行信息、隐私和反馈"), ("About and updates", "Find release information", "Updates, privacy and feedback")),
    "dashboard": (("在线仪表盘", "组合实时数据", "多设备、组件、过滤与布局"), ("Online dashboard", "Combine live data", "Multiple sources, widgets, filters and layouts")),
}
REQUIRED = tuple(FEATURES)[:18]
CANVAS = (1920, 1080)
ACCENT = (40, 112, 163)
WHITE = (46, 63, 77)  # Primary text on light artwork
MUTED = (84, 101, 117)
BACKGROUND_START = (238, 246, 252)
BACKGROUND_END = (250, 242, 245)


def capture_path(directory: Path, stem: str) -> Path | None:
    options = [directory / (stem + suffix) for suffix in (".jpg", ".jpeg", ".png")]
    return next((p for p in options if p.is_file()), None)


def load_capture(path: Path) -> Image.Image:
    with Image.open(path) as im:
        im.load()
        if min(im.size) < 400:
            raise ValueError(f"Capture is too small: {path}")
        # Preserve all captured pixels and the aspect ratio; no screenshot retouching.
        return ImageOps.exif_transpose(im).convert("RGB")


def font_path(explicit: Path | None, bold: bool) -> Path:
    if explicit:
        if not explicit.is_file():
            raise ValueError(f"Font not found: {explicit}")
        return explicit
    names = [
        Path("C:/Windows/Fonts/msyhbd.ttc" if bold else "C:/Windows/Fonts/msyh.ttc"),
        Path("/usr/share/fonts/opentype/noto/NotoSansCJK-Bold.ttc" if bold else
             "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc"),
        Path("/System/Library/Fonts/PingFang.ttc"),
    ]
    found = next((x for x in names if x.is_file()), None)
    if found is None:
        raise ValueError("Provide a Chinese-compatible font via --font and --font-bold")
    return found


def background() -> Image.Image:
    """Generate a soft blue-white to blush gradient outside the captured UI."""
    small = Image.new("RGB", (480, 270))
    pixels = small.load()
    for y in range(small.height):
        for x in range(small.width):
            u, v = x / (small.width - 1), y / (small.height - 1)
            fraction = 0.6 * u + 0.4 * v
            pixels[x, y] = tuple(
                round(a * (1 - fraction) + b * fraction)
                for a, b in zip(BACKGROUND_START, BACKGROUND_END)
            )
    return small.resize(CANVAS, Image.Resampling.BICUBIC)


def multiline_fit(draw, text, font, max_width, cjk=False):
    words = list(text) if cjk else text.split(" ")
    lines, line = [], ""
    sep = "" if cjk else " "
    for word in words:
        trial = sep.join((line, word)) if line else word
        if line and draw.textlength(trial, font=font) > max_width:
            lines.append(line)
            line = word
        else:
            line = trial
    return "\n".join((*lines, line))


def place_capture(canvas, im, region):
    x, y, w, h = region
    resized = ImageOps.contain(im, (w, h), Image.Resampling.LANCZOS)
    left, top = x + (w - resized.width) // 2, y + (h - resized.height) // 2
    # Keep the native screenshot at its original aspect ratio. Only the
    # extreme outer window corners receive an antialiased presentation mask.
    radius = max(8, round(18 * resized.width / 1320))
    size = resized.size
    mask = Image.new("L", (size[0] * 4, size[1] * 4))
    ImageDraw.Draw(mask).rounded_rectangle(
        (0, 0, size[0] * 4 - 1, size[1] * 4 - 1), radius=radius * 4, fill=255
    )
    mask = mask.resize(size, Image.Resampling.LANCZOS)

    # A near-invisible cool-gray shadow and a two-tone hairline keep the
    # window separated from the pale background without a heavy dark frame.
    shadow = Image.new("L", canvas.size)
    shadow.paste(mask.point(lambda value: value * 7 // 255), (left, top + 2))
    shadow = shadow.filter(ImageFilter.GaussianBlur(6))
    canvas.paste((82, 103, 128), (0, 0, canvas.width, canvas.height), shadow)
    d = ImageDraw.Draw(canvas)
    d.rounded_rectangle(
        (left - 2, top - 2, left + size[0] + 1, top + size[1] + 1),
        radius=radius + 2, fill=(204, 215, 224),
    )
    d.rounded_rectangle(
        (left - 1, top - 1, left + size[0], top + size[1]),
        radius=radius + 1, fill=(250, 252, 254),
    )
    canvas.paste(resized, (left, top), mask)
    return left, top + resized.height


def logo(canvas, draw, icon, bold):
    canvas.paste(icon, (72, 64), icon)
    draw.text((157, 77), "JANUS", font=bold(31), fill=WHITE)
    draw.rectangle((72, 158, 142, 161), fill=ACCENT)
    draw.rectangle((147, 158, 170, 161), fill=(246, 143, 182))


def render_feature(base, icon, item, im, en, regular, bold):
    canvas = base.copy()
    d = ImageDraw.Draw(canvas)
    logo(canvas, d, icon, bold)
    tag, title, subtitle = FEATURES[item][int(en)]
    d.text((72, 310), tag, font=bold(30), fill=ACCENT)
    title_font = bold(48 if not en else 43)
    title = multiline_fit(d, title, title_font, 430, not en)
    d.multiline_text((72, 368), title, font=title_font, fill=WHITE, spacing=4)
    bottom = d.multiline_textbbox((72, 368), title, font=title_font, spacing=4)[3]
    subtitle_font = regular(27 if not en else 25)
    subtitle = multiline_fit(d, subtitle, subtitle_font, 390, not en)
    d.multiline_text((72, bottom + 32), subtitle, font=subtitle_font, fill=MUTED, spacing=12)
    d.text((72, 1004), "DEVICE DEBUGGING", font=regular(19), fill=MUTED)
    place_capture(canvas, im, (535, 53, 1320, 974))
    return canvas


def render_overview(base, icon, shots, en, regular, bold):
    canvas = base.copy()
    d = ImageDraw.Draw(canvas)
    canvas.paste(icon, (75, 57), icon)
    title = "Janus device workspace" if en else "Janus 设备调试工作台"
    desc = ("Connect, inspect, decode, plot, and automate."
            if en else "连接、收发、解析、绘图与自动化。")
    d.text((155, 52), title, font=bold(48), fill=WHITE)
    d.text((158, 119), desc, font=regular(29), fill=MUTED)
    d.rectangle((75, 190, 160, 193), fill=ACCENT)
    d.rectangle((167, 190, 191, 193), fill=(246, 143, 182))
    for key, region in [
        ("uart", (80, 235, 510, 337)),
        ("automation", (80, 646, 510, 337)),
        ("waveform", (630, 235, 1195, 748)),
    ]:
        left, bottom = place_capture(canvas, shots[key], region)
        d.text((left, bottom + 13), FEATURES[key][int(en)][0], font=bold(24), fill=WHITE)
    return canvas


def save_jpeg(im, path):
    im.save(path, format="JPEG", quality=91, optimize=True, subsampling=0)


def save_carousel(frames, path):
    # Repository README accepts an ordinary GIF image; no scripts, external hosting,
    # or generated interface pixels. The linked static gallery is also available.
    small = [
        im.resize((1152, 648), Image.Resampling.LANCZOS)
        .quantize(colors=256, method=Image.Quantize.MEDIANCUT)
        for im in frames
    ]
    small[0].save(path, format="GIF", save_all=True,
                  append_images=small[1:], duration=2800, loop=0, disposal=2, optimize=True)


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("captures", type=Path)
    p.add_argument("--output", type=Path, default=ROOT / "docs/readme/images")
    p.add_argument("--font", type=Path)
    p.add_argument("--font-bold", type=Path)
    p.add_argument("--allow-english-fallback", action="store_true",
                   help="Use the same native capture under translated artwork when English UI capture is unavailable")
    p.add_argument("--only", nargs="+", choices=FEATURES,
                   help="Render individual cards only, without overview/carousel")
    args = p.parse_args()
    if args.captures.resolve() == args.output.resolve():
        p.error("Capture and promotion output directories must differ")
    try:
        regular_path, bold_path = font_path(args.font, False), font_path(args.font_bold, True)
        regular = lambda n: ImageFont.truetype(str(regular_path), n)
        bold = lambda n: ImageFont.truetype(str(bold_path), n)
        icon = Image.open(ROOT / "assets/icons/app_icon_128.png").convert("RGBA")
        icon = icon.resize((65, 65), Image.Resampling.LANCZOS)
        stems = args.only or [*REQUIRED, *[s for s in FEATURES if s not in REQUIRED and capture_path(args.captures, s)]]
        all_shots = {}
        fallback = []
        for en in (False, True):
            suffix = "-en" if en else ""
            shots = {}
            for stem in stems:
                path = capture_path(args.captures, stem + suffix)
                if not path and en and args.allow_english_fallback:
                    path = capture_path(args.captures, stem)
                    if path:
                        fallback.append(stem)
                if not path:
                    raise ValueError(f"Missing native capture: {stem + suffix}")
                shots[stem] = load_capture(path)
            all_shots[en] = shots
        base = background()
        args.output.mkdir(parents=True, exist_ok=True)
        for en, shots in all_shots.items():
            suffix = "-en" if en else ""
            cards = {}
            for stem, im in shots.items():
                card = render_feature(base, icon, stem, im, en, regular, bold)
                save_jpeg(card, args.output / f"{stem}{suffix}.jpg")
                if stem in {"uart", "waveform", "mqtt", "automation"}:
                    cards[stem] = card
            if not args.only:
                overview = render_overview(base, icon, shots, en, regular, bold)
                save_jpeg(overview, args.output / f"overview{suffix}.jpg")
                save_carousel([overview, *[cards[k] for k in ("uart", "waveform", "mqtt", "automation")]],
                              args.output / f"carousel{suffix}.gif")
        print(f"Rendered {len(stems)} feature cards in two languages.")
        if fallback:
            print("Translated captions over original capture for:", ", ".join(fallback))
    except (ValueError, OSError) as exc:
        p.exit(1, f"{exc}\n")


if __name__ == "__main__":
    main()
