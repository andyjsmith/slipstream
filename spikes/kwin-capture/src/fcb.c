// frame-callback rate of KWin: a small always-animating shm window
#include <wayland-client.h>
#include <stdio.h>
#include <string.h>
#include <stdlib.h>
#include <time.h>
#include <unistd.h>
#include <sys/mman.h>
#include "xdg.h"
static struct wl_compositor*c;static struct wl_shm*sh;static struct xdg_wm_base*w;static struct wl_surface*s;static struct wl_buffer*b[2];static uint32_t*px;static int n,k,ok;static double t0,last,g[100000];
static double now(){struct timespec t;clock_gettime(CLOCK_MONOTONIC,&t);return t.tv_sec*1e3+t.tv_nsec/1e6;}
static void reg(void*d,struct wl_registry*r,uint32_t i,const char*f,uint32_t v){if(!strcmp(f,"wl_compositor"))c=wl_registry_bind(r,i,&wl_compositor_interface,4);else if(!strcmp(f,"wl_shm"))sh=wl_registry_bind(r,i,&wl_shm_interface,1);else if(!strcmp(f,"xdg_wm_base"))w=wl_registry_bind(r,i,&xdg_wm_base_interface,1);}
static void rem(void*d,struct wl_registry*r,uint32_t i){}static const struct wl_registry_listener rl={reg,rem};
static void ping(void*d,struct xdg_wm_base*x,uint32_t q){xdg_wm_base_pong(x,q);}static const struct xdg_wm_base_listener wl={ping};
static void draw();static void fr(void*d,struct wl_callback*q,uint32_t t){double x=now();wl_callback_destroy(q);if(last)g[k++]=x-last;last=x;draw();}static const struct wl_callback_listener cl={fr};
static void draw(){n++;uint32_t*p=px+(n&1)*400*300;for(int i=0;i<400*300;i++)p[i]=0xff000000|(n*4+i);struct wl_callback*q=wl_surface_frame(s);wl_callback_add_listener(q,&cl,0);wl_surface_attach(s,b[n&1],0,0);wl_surface_damage_buffer(s,0,0,400,300);wl_surface_commit(s);}
static void cf(void*d,struct xdg_surface*x,uint32_t q){xdg_surface_ack_configure(x,q);if(!ok){ok=1;draw();}}static const struct xdg_surface_listener sl={cf};
static void tc(void*d,struct xdg_toplevel*t,int32_t a,int32_t h,struct wl_array*r){}static void tcl(void*d,struct xdg_toplevel*t){}static const struct xdg_toplevel_listener tl={tc,tcl};
static int cmp(const void*a,const void*b){double d=*(double*)a-*(double*)b;return d<0?-1:d>0;}
int main(int a,char**v){struct wl_display*d=wl_display_connect(0);if(!d)return 1;struct wl_registry*r=wl_display_get_registry(d);wl_registry_add_listener(r,&rl,0);wl_display_roundtrip(d);xdg_wm_base_add_listener(w,&wl,0);int f=memfd_create("x",0),z=400*300*4;ftruncate(f,z*2);px=mmap(0,z*2,3,MAP_SHARED,f,0);struct wl_shm_pool*p=wl_shm_create_pool(sh,f,z*2);b[0]=wl_shm_pool_create_buffer(p,0,400,300,1600,1);b[1]=wl_shm_pool_create_buffer(p,z,400,300,1600,1);s=wl_compositor_create_surface(c);struct xdg_surface*x=xdg_wm_base_get_xdg_surface(w,s);xdg_surface_add_listener(x,&sl,0);struct xdg_toplevel*t=xdg_surface_get_toplevel(x);xdg_toplevel_add_listener(t,&tl,0);wl_surface_commit(s);t0=now();double L=atof(v[1])*1e3;while(now()-t0<L&&wl_display_dispatch(d)>=0);qsort(g,k,8,cmp);printf("FCB %s: %.1f fps | gap ms p50 %.1f p95 %.1f max %.1f\n",v[2],k/((now()-t0)/1e3),g[k/2],g[k*95/100],g[k-1]);}
