# A window full of files to drag
import gi, sys
gi.require_version('Gtk','4.0')
from gi.repository import Gtk, Gdk, Gio
def act(app):
    w=Gtk.ApplicationWindow(application=app,title='source',default_width=300,default_height=300)
    l=Gtk.Label(label='drag me'); l.set_hexpand(True); l.set_vexpand(True)
    s=Gtk.DragSource(actions=Gdk.DragAction.COPY)
    s.connect('prepare',lambda *a: Gdk.ContentProvider.new_for_value(Gdk.FileList.new_from_list([Gio.File.new_for_path(p) for p in sys.argv[1:]])))
    l.add_controller(s); w.set_child(l); w.present()
a=Gtk.Application(application_id='x.src'); a.connect('activate',act); a.run([])
