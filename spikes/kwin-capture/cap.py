import os,sys,time,subprocess,glob
import gi; gi.require_version("Gst","1.0"); gi.require_version("GstApp","1.0")
from gi.repository import Gst,GLib,GstApp
import dbus,dbus.mainloop.glib
dbus.mainloop.glib.DBusGMainLoop(set_as_default=True); Gst.init(None)
bus=dbus.SessionBus(); loop=GLib.MainLoop(); APP="org.rdtest.Host"
P=bus.get_object("org.freedesktop.portal.Desktop","/org/freedesktop/portal/desktop")
try: dbus.Interface(P,"org.freedesktop.host.portal.Registry").Register(APP,dbus.Dictionary({},signature="sv")); print("register ok")
except Exception as e: print("register:",e)
S=bus.get_object("org.freedesktop.impl.portal.PermissionStore","/org/freedesktop/impl/portal/PermissionStore")
dbus.Interface(S,"org.freedesktop.impl.portal.PermissionStore").SetPermission("kde-authorized",True,"remote-desktop",APP,dbus.Array(["yes"],signature="s"))
n=[0]; me=bus.get_unique_name()[1:].replace(".","_")
def req(fn,*a,**o):
    n[0]+=1; tok="t%d"%n[0]; r={}
    path="/org/freedesktop/portal/desktop/request/%s/%s"%(me,tok)
    m=bus.add_signal_receiver(lambda c,d:(r.update(c=int(c),d=d),loop.quit()),"Response","org.freedesktop.portal.Request",path=path)
    o["handle_token"]=tok; fn(*a,dbus.Dictionary(o,signature="sv"))
    t=GLib.timeout_add(8000,loop.quit); loop.run(); m.remove(); (GLib.source_remove(t) if r else None)
    if not r: print("TIMEOUT (consent dialog?)",fn._method_name); sys.exit(1)
    if r["c"]: print("DENIED",fn._method_name,r); sys.exit(1)
    return r["d"]
R=dbus.Interface(P,"org.freedesktop.portal.RemoteDesktop"); C=dbus.Interface(P,"org.freedesktop.portal.ScreenCast")
pr=dbus.Interface(P,"org.freedesktop.DBus.Properties")
print("source types",int(pr.Get("org.freedesktop.portal.ScreenCast","AvailableSourceTypes")),"cursor modes",int(pr.Get("org.freedesktop.portal.ScreenCast","AvailableCursorModes")))
s=req(R.CreateSession,session_handle_token="s1")["session_handle"]
req(R.SelectDevices,s,types=dbus.UInt32(3))
req(C.SelectSources,s,types=dbus.UInt32(int(os.environ.get("SRC","1"))),cursor_mode=dbus.UInt32(4))
d=req(R.Start,s,""); st=d.get("streams",[]); print("started, no dialog. streams:",[(int(a),{str(k):str(v) for k,v in b.items()}) for a,b in st])
try: R.ConnectToEIS(s,dbus.Dictionary({},signature="sv")).take(); print("input via libei: ok")
except Exception as e: print("eis:",e)
fd=C.OpenPipeWireRemote(s,dbus.Dictionary({},signature="sv")).take()
ser=str(st[0][1].get("pipewire-serial",""))
pc=subprocess.Popen(["/s/pwc",ser,os.environ.get("NB","8"),os.environ.get("MF","60")])
cap=[""]; FR=[]
def frames(t0,t1): return [l for l in (list(map(float,x.split())) for x in open("/tmp/frames") if x.count(" ")==5 and x.endswith("\n")) if t0<=l[0]<=t1]
def cpu(name):
    t=0
    for q in glob.glob("/proc/[0-9]*/comm"):
        try:
            if open(q).read().strip()==name: v=open(q[:-4]+"stat").read().rsplit(")",1)[1].split(); t+=int(v[11])+int(v[12])
        except OSError: pass
    return t*1000/os.sysconf("SC_CLK_TCK")
def msg(b,m):
    if m.type==Gst.MessageType.ERROR: print("GST",m.parse_error(),flush=True)
    return True
def phase(nm,sec=int(os.environ.get("SEC","7"))):
    GLib.timeout_add(1500,loop.quit); loop.run(); T=[]; a=[cpu("kwin_wayland"),cpu("foot"),cpu("pwc")]; t0=time.monotonic()
    GLib.timeout_add(sec*1000,loop.quit); loop.run(); w=time.monotonic()-t0; F=frames(t0,t0+w); T=[x[0] for x in F]; b=[cpu("kwin_wayland"),cpu("foot"),cpu("pwc")]
    g=sorted((y-x)*1000 for x,y in zip(T,T[1:])); q=lambda z:g[min(len(g)-1,int(len(g)*z))] if g else 0
    print("%-14s (%.1fs) %5.1f fps | gap ms p50 %.1f p95 %.1f p99 %.1f max %.1f | cpu%% of one core: kwin %.0f, terminal %.0f, capture %.0f"%(nm,w,len(T)/w,q(.5),q(.95),q(.99),g[-1] if g else 0,*[(y-x)/w/10 for x,y in zip(a,b)]),flush=True); F and print("   seq gaps(kwin-dropped) %d | delivery-pts ms %.1f | damage rects avg %.1f, area %.0f%%"%(sum(int(y[2]-x[2]-1) for x,y in zip(F,F[1:]) if y[2]>x[2]),sum(x[0]-x[1] for x in F)/len(F)*1e3,sum(x[4] for x in F)/len(F),sum(x[5] for x in F)/len(F)/20736),flush=True)
K=dbus.Interface(bus.get_object("org.kde.KWin","/Scripting",introspect=False),"org.kde.kwin.Scripting")
def script(js,name):
    open("/tmp/%s.js"%name,"w").write(js); i=int(K.loadScript("/tmp/%s.js"%name,name)); dbus.Interface(bus.get_object("org.kde.KWin","/Scripting/Script%d"%i,introspect=False),"org.kde.kwin.Script").run()
GLib.timeout_add(1500,loop.quit); loop.run()
script("for(const w of workspace.windowList()) if(w.normalWindow){w.setMaximize(false,false);w.frameGeometry={x:50,y:50,width:1150,height:750};}","size")
phase("idle",3); print("  format:",cap[0])
script("let t=new QTimer();t.interval=4;let n=0;t.timeout.connect(()=>{n+=5;for(const w of workspace.windowList())if(w.normalWindow){const r=700,q=n%(2*r);w.frameGeometry={x:q<r?q:2*r-q,y:50+(n/5)%200,width:1150,height:750};}});t.start();","mv")
phase("window drag"); K.unloadScript("mv"); open("/tmp/go","w").close(); phase("fast scroll")

if os.environ.get("FCB"):
    K.unloadScript("mv"); subprocess.run(["pkill","foot"]); subprocess.run(["/s/fcb","4","with capture"]); pc.terminate(); time.sleep(.5); subprocess.run(["/s/fcb","4","no capture"])
else: pc.terminate()
