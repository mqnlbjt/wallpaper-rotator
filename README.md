# Wallpaper Rotator (GNOME 壁纸自动切换)

适用于 Manjaro GNOME 49.4 的托盘壁纸自动切换工具。  
从外部 API 获取图片并设置为 GNOME 壁纸，支持托盘控制、收藏与设置窗口。

## 功能

- 托盘菜单：开始/暂停、下一张、❤ 收藏、设置、退出
- 设置窗口：多来源、切换间隔、保留数量、保存目录、收藏目录/权重、自动启动
- 多来源权重随机
- 自动缓存并清理旧壁纸（默认保留 5 张）
- systemd 用户服务 + 开机自启
- 收藏当前壁纸到本地目录，并作为来源参与轮换（可调权重）

## 系统要求

- GNOME 桌面环境
- 已启用 AppIndicator 扩展（GNOME 托盘图标显示）

依赖包（Manjaro/Arch）：

```bash
sudo pacman -S --needed gtk3 libappindicator
```

Rust 环境：

```bash
sudo pacman -S --needed rustup
rustup default stable
```

## 构建与运行

```bash
cargo build
cargo run
```

运行后托盘会出现图标，点击 “Settings” 填写来源即可。

## 多来源与 API 要求

当前版本支持多来源 + 权重随机，默认无鉴权，API 直接返回图片二进制：

- 请求方法：GET
- 响应：图片二进制（png/jpg/webp/bmp 均可）

配置多来源的方法：在设置窗口里填写多行，每行一个来源。格式：

```
https://source-a.example.com/wallpaper 5
https://source-b.example.com/wallpaper 1
```

说明：

- 每行 `URL [weight]`
- weight 可省略，默认 1
- 也支持 `URL,weight`（逗号分隔）
- 收藏目录会作为本地来源参与轮换，通过 “Favorites weight” 控制权重
  - 设置为 0 可禁用收藏来源

## 配置文件

配置文件路径：

```
~/.config/wallpaper-rotator/config.toml
```

壁纸缓存目录：

```
~/.local/share/wallpaper-rotator/wallpapers/
```

示例配置：

```toml
sources = [
  { url = "https://source-a.example.com/wallpaper", weight = 5 },
  { url = "https://source-b.example.com/wallpaper", weight = 1 },
]
api_url = ""
interval_minutes = 30
keep_n = 5
save_dir = "/home/you/.local/share/wallpaper-rotator/wallpapers"
favorites_dir = "/home/you/.local/share/wallpaper-rotator/wallpapers/favorites"
favorites_weight = 1
auto_start = true
```

## systemd 用户服务（开机自启）

安装（编译 + 安装二进制 + 服务 + 桌面入口）：

```bash
bash scripts/install-systemd-user.sh
```

卸载：

```bash
bash scripts/uninstall-systemd-user.sh
```

常用命令：

```bash
systemctl --user status wallpaper-rotator.service
journalctl --user -u wallpaper-rotator.service -f
```

## 常见问题

1) 托盘图标不可见  
   请确认 GNOME 已安装并启用 AppIndicator 扩展。

2) 壁纸不切换  
   检查来源是否可访问；也可查看日志：

```bash
journalctl --user -u wallpaper-rotator.service -f
```

3) 下载失败或超时  
   网络问题或 API 不稳定时会跳过本次，等待下次定时。
