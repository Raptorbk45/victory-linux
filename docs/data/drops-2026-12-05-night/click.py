import json,subprocess,time
from evdev import UInput, ecodes as e
cl=json.loads(subprocess.run(['hyprctl','clients','-j'],capture_output=True,text=True).stdout)
w=[c for c in cl if c['class']=='steam_proton' or c['title']=='VIctory'][0]
x=w['at'][0]+w['size'][0]//2; y=w['at'][1]+w['size'][1]//2
print(subprocess.run(['hyprctl','dispatch',f'hl.dsp.focus({{ window = "address:{w["address"]}" }})'],capture_output=True,text=True).stdout.strip())
print(subprocess.run(['hyprctl','dispatch',f'hl.dsp.cursor.move({{x={x},y={y}}})'],capture_output=True,text=True).stdout.strip())
ui=UInput({e.EV_KEY:[e.BTN_LEFT,e.BTN_RIGHT],e.EV_REL:[e.REL_X,e.REL_Y]},name='click-mouse'); time.sleep(0.5)
ui.write(e.EV_KEY,e.BTN_LEFT,1); ui.syn(); time.sleep(0.08); ui.write(e.EV_KEY,e.BTN_LEFT,0); ui.syn(); time.sleep(0.3); ui.close()
print('clicked',x,y, subprocess.run(['hyprctl','activewindow','-j'],capture_output=True,text=True).stdout[:200].replace('\n',' '))
