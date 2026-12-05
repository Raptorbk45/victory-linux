#!/usr/bin/env python3
# Unattended run: launch the game with given VAR=value args, click to load the save,
# wait SCENE seconds after the world appears, close the game, check the kernel log.
# usage: autorun.py <name> [VAR=value ...]   -> /tmp/game-run-<name>.log
import sys, os, re, time, json, subprocess, signal, datetime
name, args = sys.argv[1], sys.argv[2:]
SCENE = int(os.environ.get('SCENE', '124')); REPO = '/home/emilianolx/victorylinux/.scratch/victory-xmem'
LOG = f'/tmp/game-run-{name}.log'; OUT = open(f'/tmp/opencode/autorun-{name}.txt', 'w', buffering=1)
A = re.compile(r'\x1b\[[0-9;]*m')
def say(m): OUT.write(time.strftime('%H:%M:%S ') + m + '\n')
def game_pids():
    r = []
    for p in os.listdir('/proc'):
        if p.isdigit():
            try: c = open(f'/proc/{p}/cmdline', 'rb').read().replace(b'\0', b' ')
            except OSError: continue
            if b'victory.exe run' in c or b'victory.exe' in c and b'start.exe' in c: r.append(int(p))
    return r
if game_pids(): say('game already running: abort'); sys.exit(2)
import evdev
from evdev import UInput, ecodes as e
ui = UInput({e.EV_KEY: [e.BTN_LEFT, e.BTN_RIGHT], e.EV_REL: [e.REL_X, e.REL_Y]}, name='autorun-mouse')
def click():
    ui.write(e.EV_REL, e.REL_X, 5); ui.syn(); time.sleep(0.05); ui.write(e.EV_REL, e.REL_X, -5); ui.syn(); time.sleep(0.1)
    ui.write(e.EV_KEY, e.BTN_LEFT, 1); ui.syn(); time.sleep(0.08); ui.write(e.EV_KEY, e.BTN_LEFT, 0); ui.syn()
def game_window():
    try: cl = json.loads(subprocess.run(['hyprctl', 'clients', '-j'], capture_output=True, text=True).stdout)
    except Exception: return None
    best = None
    for c in cl:
        t = (c.get('class', '') + ' ' + c.get('title', '') + ' ' + c.get('initialClass', '')).lower()
        if c.get('class','') == 'steam_proton' or c.get('title','') == 'VIctory':
            if best is None or c['size'][0] * c['size'][1] > best['size'][0] * best['size'][1]: best = c
    return best
since = datetime.datetime.now().strftime('%Y-%m-%d %H:%M:%S')
cmd = f"cd {REPO} && ./run.sh play {' '.join(args)} 2>&1 | tee {LOG}"
say('launch: ' + cmd)
proc = subprocess.Popen(['bash', '-c', cmd], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, start_new_session=True)
def world_up():
    try:
        for raw in open(LOG, errors='replace').read().splitlines()[-60:]:
            s = A.sub('', raw)
            m = re.search(r'stats: second fps=([\d.]+).*?draws=([\d.]+)', s)
            if m and float(m[2]) > 800: return True
    except OSError: pass
    return False
def clicked_ok():
    try: return 'input context changed menu=false' in A.sub('', open(LOG, errors='replace').read())
    except OSError: return False
def menu_up():
    try: return "keyboard's events now reach" in A.sub('', open(LOG, errors='replace').read())
    except OSError: return False
t0 = time.time(); clicked = 0; world = None
while time.time() - t0 < 900:
    time.sleep(2)
    if proc.poll() is not None: say('game exited early'); break
    if world_up(): world = time.time(); say('world up'); break
    if menu_up() and clicked < 6 and time.time() - globals().get('last_click', 0) > 20 and not clicked_ok():
        w = game_window()
        if w:
            x = w['at'][0] + w['size'][0] // 2; y = w['at'][1] + w['size'][1] // 2
            subprocess.run(['hyprctl', 'dispatch', f"hl.dsp.focus({{ window = \"address:{w['address']}\" }})"], capture_output=True)
            subprocess.run(['hyprctl', 'dispatch', f'hl.dsp.cursor.move({{x={x},y={y}}})'], capture_output=True)
            time.sleep(4); time.sleep(0.3); click(); clicked += 1; globals()['last_click'] = time.time()
            if clicked <= 3 or clicked % 10 == 0: say(f'click #{clicked} at {x},{y} on {w.get("class")} / {w.get("title")}')
if world:
    end = world + SCENE
    while time.time() < end and proc.poll() is None: time.sleep(2)
    say('scene time over')
for p in game_pids():
    try: os.kill(p, signal.SIGTERM)
    except OSError: pass
time.sleep(8)
for p in game_pids():
    try: os.kill(p, signal.SIGKILL)
    except OSError: pass
try: os.killpg(proc.pid, signal.SIGTERM)
except OSError: pass
time.sleep(3)
k = subprocess.run(['bash', '-c', f"journalctl -k --since '{since}' --no-pager | grep -iE 'amdgpu.*(page fault|PROTECTION_FAULT|timeout|reset)'"], capture_output=True, text=True).stdout
say('kernel: ' + ('LIMPIO' if not k.strip() else 'EVENTOS\n' + k[:2000]))
say('done; game pids left: ' + str(game_pids()))
