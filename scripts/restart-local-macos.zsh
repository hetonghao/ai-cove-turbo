#!/bin/zsh
set -euo pipefail
cd "${0:A:h:h}"

fail() {
  print -u2 -- "$1"
  exit 1
}

export CARGO_TARGET_DIR="$PWD/src-tauri/target"
release="$CARGO_TARGET_DIR/release"
bundle_id=com.aicove.turbo
instance_lock="$HOME/Library/Application Support/$bundle_id/desktop-instance.lock"
app_name='AI Cove Turbo.app'
binary='Contents/MacOS/ai-cove-turbo'

mkdir -p "$release"
zmodload zsh/system
touch "$CARGO_TARGET_DIR/restart-local.lock"
zsystem flock -t 0 -f lock_fd "$CARGO_TARGET_DIR/restart-local.lock" || fail 'Turbo 验收脚本正在运行。'

version=$(node scripts/desktop-version.mjs)
print "正在构建当前工作区的 Turbo $version…"
[[ -x node_modules/.bin/tauri ]] || npm ci
# 本地验收只需要临时签名，由系统在打包后签名，跳过 Tauri 的公证流程。
env -u APPLE_SIGNING_IDENTITY npm run desktop:build -- --ci --bundles app
built="$release/bundle/macos/$app_name"
[[ -x "$built/$binary" ]] || fail '找不到本地 Turbo 可执行文件。'
[[ $(plutil -extract CFBundleIdentifier raw "$built/Contents/Info.plist") == "$bundle_id" ]] || fail '本地应用标识与正式版不一致。'
[[ $(plutil -extract CFBundleShortVersionString raw "$built/Contents/Info.plist") == "$version" ]] || fail '构建版本与当前工作区不一致，已取消重启。'
codesign --force --sign - --options runtime "$built"
codesign --verify --deep --strict "$built"

instance_pid() {
  lsof -nP -t -a -u "$UID" "$instance_lock" 2>/dev/null || true
}

# 两个目录轮换，重复验收时构建过程不会覆盖正在运行的应用。
previous_pid=$(instance_pid)
previous_app=''
next_app="$release/acceptance-a/$app_name"
if [[ -n $previous_pid ]]; then
  [[ $previous_pid == <-> ]] || fail '无法唯一确定当前 Turbo 进程。'
  executable=$(ps -ww -p "$previous_pid" -o comm=)
  [[ $executable == */"$app_name/$binary" ]] || fail '配置目录由其他进程使用。'
  previous_app=${executable%/$binary}
  if [[ $previous_app == "$next_app" ]]; then
    next_app="$release/acceptance-b/$app_name"
  fi
fi
mkdir -p "${next_app:h}"
rsync -a --delete --checksum "$built/" "$next_app/"
codesign --verify --deep --strict "$next_app"
cmp -s "$built/$binary" "$next_app/$binary" || fail '待启动程序与本次构建不一致，已取消重启。'

if [[ -n $previous_pid ]]; then
  print "正在退出 Turbo（PID $previous_pid）…"
  osascript -l JavaScript -e '
    ObjC.import("AppKit")
    function run([pid, identifier, path]) {
      const app = $.NSRunningApplication.runningApplicationWithProcessIdentifier(Number(pid))
      if (ObjC.unwrap(app.bundleIdentifier) !== identifier || ObjC.unwrap(app.bundleURL.path) !== path) {
        throw new Error("Turbo 进程已变化，请重新运行验收脚本")
      }
      if (!app.terminate) throw new Error("无法请求当前 Turbo 退出")
    }' "$previous_pid" "$bundle_id" "$previous_app"
  for attempt in {1..150}; do
    kill -0 "$previous_pid" 2>/dev/null || break
    sleep 0.1
  done
  if kill -0 "$previous_pid" 2>/dev/null; then
    fail 'Turbo 在 15 秒内未退出，请检查当前窗口。'
  fi
fi

if open -n "$next_app"; then
  for attempt in {1..50}; do
    pid=$(instance_pid)
    if [[ $pid == <-> && $(ps -ww -p "$pid" -o comm=) == "$next_app/$binary" ]]; then
      print "本地 Turbo $version 已启动，使用原配置目录（PID $pid）"
      exit 0
    fi
    sleep 0.2
  done
fi

if [[ -n $previous_app && -z $(instance_pid) ]]; then
  print -u2 '本地版启动失败，正在重新打开上一版 Turbo。'
  open "$previous_app"
fi
fail '未能确认本地 Turbo 已取得原配置的单实例锁。'
