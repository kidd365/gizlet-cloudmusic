#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."
qa=build/qa030
test -s "$qa/card/Music/tone.flac"
target_dir=${CARGO_TARGET_DIR:-"$PWD/target"}
export CLOUDWAVE_TF2="$PWD/$qa/card" LIBGL_ALWAYS_SOFTWARE=1 CLOUDWAVE_AUDIO_STATS=1
export GIZLET_SAVE_DIR
GIZLET_SAVE_DIR=$(mktemp -d)
export XDG_CACHE_HOME="$GIZLET_SAVE_DIR/cache"
trap 'rm -rf -- "$GIZLET_SAVE_DIR"' EXIT
mkdir -p "$GIZLET_SAVE_DIR/accounts/0"
./scripts/dev.sh build
for stage in 1 2 3; do
    export QA_STAGE=$stage
    export RAYUI_WINDOW=640x480 GIZLET_LANG=zh-CN
    if [[ $stage == 2 ]]; then export RAYUI_WINDOW=1024x768 GIZLET_LANG=en; fi
    python3 - <<'PY'
import json,os
from pathlib import Path
stage=int(os.environ["QA_STAGE"])
data={"settings":{"start":"Local","stage":stage,"large_ui":True,"power":1,"sound":{"crossfade":1}}}
(Path(os.environ["GIZLET_SAVE_DIR"])/"accounts/0/state.json").write_text(json.dumps(data))
PY
    export RAYUI_SCRIPT="wait:45,shot:$qa/home-$stage.png,a,wait:8,a,wait:50,shot:$qa/stage-$stage.png,wait:215,shot:$qa/transition-$stage.png,a,wait:10,quit"
    timeout 40s xvfb-run -a -s "-screen 0 ${RAYUI_WINDOW}x24" "$target_dir/debug/gizlet-cloudmusic" 2>&1 | tee "$qa/stage-$stage.log"
    grep -qx 'Audio refill misses: 0' "$qa/stage-$stage.log"
    python3 - <<'PY'
import json,os
from pathlib import Path
data=json.loads((Path(os.environ["GIZLET_SAVE_DIR"])/"accounts/0/state.json").read_text())
print("theme",os.environ["QA_STAGE"],"queue index",data["queue_index"],"position",data["resume_ms"],"week",data["library"]["week"]["millis"])
assert data["queue_index"]>0 and data["resume_ms"]>0
assert data["library"]["week"]["millis"]>3000
PY
done
