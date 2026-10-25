#!/usr/bin/env bash
# Run with bash. Prefer existing installations and package managers.
set -euo pipefail
directory=''
check_tools() {
  local candidate="$1" tool
  for tool in ffmpeg ffprobe ffplay; do
    [[ -x "$candidate/$tool" ]] && "$candidate/$tool" -version >/dev/null 2>&1 || return 1
  done
}
config="${FOLDER_MEDIA_TOOLS_CONFIG:-$HOME/.folder/media-tools.json}"
if [[ "$config" != /* ]]; then
  printf '%s\n' 'FOLDER_MEDIA_TOOLS_CONFIG must be an absolute file path.' >&2
  exit 1
fi
# Validate saved settings before any package-manager or download side effects.
if command -v python3 >/dev/null 2>&1; then
  saved_directory="$(python3 - "$config" <<'PY'
import json, pathlib, sys
path = pathlib.Path(sys.argv[1])
if path.exists() or path.is_symlink():
    try:
        value = json.loads(path.read_text(encoding='utf-8'))
        if (type(value) is not dict or set(value) != {'version', 'directory'}
                or type(value['version']) is not int or value['version'] != 1
                or not isinstance(value['directory'], str) or not pathlib.Path(value['directory']).is_absolute()):
            raise ValueError('Unsupported config schema')
    except (OSError, ValueError, TypeError) as error:
        raise SystemExit(f'Invalid existing config; preserved: {path}: {error}')
    print(value['directory'])
PY
)"
  if [[ -n "$saved_directory" ]] && check_tools "$saved_directory"; then
    printf '%s\n' 'FFmpeg is ready. In Folder DIT, click FFmpeg tools > Recheck.'
    exit 0
  fi
elif [[ -e "$config" || -L "$config" ]]; then
  printf 'Cannot validate existing config without Python 3; preserved: %s\nSelect an existing ffmpeg executable manually in Folder DIT.\n' "$config" >&2
  exit 1
fi
if command -v ffmpeg >/dev/null 2>&1; then
  candidate="$(dirname "$(command -v ffmpeg)")"
  if check_tools "$candidate"; then directory="$candidate"; fi
fi
if ! command -v brew >/dev/null 2>&1; then
  if [[ -x /opt/homebrew/bin/brew ]]; then
    export PATH="/opt/homebrew/bin:$PATH"
  elif [[ -x /usr/local/bin/brew ]]; then
    export PATH="/usr/local/bin:$PATH"
  fi
fi
if [[ -z "$directory" ]] && command -v brew >/dev/null 2>&1; then
  if brew install ffmpeg; then
    candidate="$(brew --prefix ffmpeg)/bin"
    if check_tools "$candidate"; then directory="$candidate"; fi
  fi
fi
if [[ -z "$directory" ]] && command -v port >/dev/null 2>&1; then
  if sudo port install ffmpeg; then
    candidate="$(dirname "$(command -v port)")"
    if check_tools "$candidate"; then directory="$candidate"; fi
  fi
fi
if [[ -z "$directory" ]]; then
  if [[ "$(uname -s)" != Darwin ]] || ! command -v python3 >/dev/null 2>&1 || ! command -v curl >/dev/null 2>&1; then
    printf '%s\n' 'No usable package manager. Get a build from https://ffmpeg.org/download.html and select ffmpeg in Folder DIT.' >&2
    exit 1
  fi
  if [[ "$(uname -m)" == arm64 ]]; then
    printf '%s\n' 'The upstream-linked macOS binaries are Intel-only. Use Homebrew or MacPorts for native Apple Silicon tools, or select an existing installation.' >&2
    exit 1
  fi
  # FFmpeg.org links to Evermeet for Intel macOS binaries. Use its info API,
  # because its former getrelease download endpoint is no longer supported.
  directory="$(python3 - <<'PY'
import json, os, pathlib, shutil, subprocess, tempfile, urllib.parse, zipfile
root = pathlib.Path.home() / '.folder' / 'tools'
root.mkdir(parents=True, exist_ok=True)
staging = pathlib.Path(tempfile.mkdtemp(prefix='ffmpeg-', dir=root))
def download(url, destination):
    parts = urllib.parse.urlsplit(url)
    if parts.scheme != 'https' or parts.netloc != 'evermeet.cx' or not parts.path.startswith('/ffmpeg/'):
        raise ValueError('Unexpected publisher download URL')
    subprocess.run(['curl', '--fail', '--location', '--proto', '=https', '--proto-redir', '=https', '--retry', '2', '--max-time', '600', '--output', str(destination), url], check=True)
try:
    for tool in ('ffmpeg', 'ffprobe', 'ffplay'):
        info = staging / (tool + '.json')
        download(f'https://evermeet.cx/ffmpeg/info/{tool}/release', info)
        metadata = json.loads(info.read_text())
        if metadata['name'] != tool:
            raise ValueError('Unexpected tool metadata')
        archive = staging / (tool + '.zip')
        download(metadata['download']['zip']['url'], archive)
        with zipfile.ZipFile(archive) as zipped:
            matches = [name for name in zipped.namelist() if name == tool]
            if len(matches) != 1:
                raise ValueError('Unexpected archive layout')
            (staging / tool).write_bytes(zipped.read(matches[0]))
        (staging / tool).chmod(0o755)
        subprocess.run([str(staging / tool), '-version'], check=True, stdout=subprocess.DEVNULL)
        info.unlink()
        archive.unlink()
except BaseException:
    shutil.rmtree(staging)
    raise
print(staging)
PY
)"
fi
# Save relative PATH entries against this cwd, preserving stable package-manager symlinks.
if [[ "$directory" != /* ]]; then
  directory="$(pwd -P)/$directory"
fi
for tool in ffmpeg ffprobe ffplay; do
  "$directory/$tool" -version >/dev/null
done
if command -v python3 >/dev/null 2>&1; then
  python3 - "$config" "$directory" <<'PY'
import json, os, pathlib, sys, tempfile
path, directory = map(pathlib.Path, sys.argv[1:])
if not path.is_absolute():
    raise SystemExit('FOLDER_MEDIA_TOOLS_CONFIG must be an absolute file path.')
def validate():
    if path.exists() or path.is_symlink():
        value = json.loads(path.read_text(encoding='utf-8'))
        if (type(value) is not dict or set(value) != {'version', 'directory'}
                or type(value['version']) is not int or value['version'] != 1
                or not isinstance(value['directory'], str) or not pathlib.Path(value['directory']).is_absolute()):
            raise SystemExit(f'Invalid existing config; preserved: {path}')
validate()
path.parent.mkdir(parents=True, exist_ok=True)
with tempfile.NamedTemporaryFile(mode='w', encoding='utf-8', dir=path.parent, delete=False) as out:
    temporary = pathlib.Path(out.name)
    json.dump({'version': 1, 'directory': str(directory)}, out)
    out.write('\n')
    out.flush()
    os.fsync(out.fileno())
try:
    validate()
    os.replace(temporary, path)
finally:
    temporary.unlink(missing_ok=True)
print('FFmpeg is ready. In Folder DIT, click FFmpeg tools > Recheck.')
PY
else
  printf 'FFmpeg installed. In Folder DIT, select this executable: %s/ffmpeg\n' "$directory"
fi
