#include <pipewire/pipewire.h>
#include <spa/param/video/format-utils.h>
#include <time.h>
static struct pw_main_loop*l;static struct pw_stream*s;static FILE*o;static int nb,mf;
static void proc(void*u){struct pw_buffer*b;while((b=pw_stream_dequeue_buffer(s))){struct timespec t;clock_gettime(CLOCK_MONOTONIC,&t);
 struct spa_meta_header*h=spa_buffer_find_meta_data(b->buffer,SPA_META_Header,sizeof*h);struct spa_meta*m=spa_buffer_find_meta(b->buffer,SPA_META_VideoDamage);int n=0;long a=0;if(m){struct spa_meta_region*r;spa_meta_for_each(r,m){if(!spa_meta_region_is_valid(r))break;n++;a+=(long)r->region.size.width*r->region.size.height;}}
 fprintf(o,"%.6f %.6f %lu %u %d %ld\n",t.tv_sec+t.tv_nsec/1e9,h?h->pts/1e9:0,h?(unsigned long)h->seq:0,b->buffer->datas[0].chunk->size,n,a);fflush(o);pw_stream_queue_buffer(s,b);}}
static void par(void*u,uint32_t id,const struct spa_pod*p){if(!p||id!=SPA_PARAM_Format)return;uint8_t x[1024];struct spa_pod_builder b=SPA_POD_BUILDER_INIT(x,sizeof x);const struct spa_pod*q[3];
 q[0]=spa_pod_builder_add_object(&b,SPA_TYPE_OBJECT_ParamBuffers,SPA_PARAM_Buffers,SPA_PARAM_BUFFERS_buffers,SPA_POD_CHOICE_RANGE_Int(nb,2,16),SPA_PARAM_BUFFERS_dataType,SPA_POD_CHOICE_FLAGS_Int(1<<SPA_DATA_MemFd|1<<SPA_DATA_MemPtr));
 q[1]=spa_pod_builder_add_object(&b,SPA_TYPE_OBJECT_ParamMeta,SPA_PARAM_Meta,SPA_PARAM_META_type,SPA_POD_Id(SPA_META_Header),SPA_PARAM_META_size,SPA_POD_Int(sizeof(struct spa_meta_header)));
 q[2]=spa_pod_builder_add_object(&b,SPA_TYPE_OBJECT_ParamMeta,SPA_PARAM_Meta,SPA_PARAM_META_type,SPA_POD_Id(SPA_META_VideoDamage),SPA_PARAM_META_size,SPA_POD_CHOICE_RANGE_Int(sizeof(struct spa_meta_region)*16,sizeof(struct spa_meta_region),sizeof(struct spa_meta_region)*16));
 pw_stream_update_params(s,q,3);}
static int nbuf;static void addb(void*u,struct pw_buffer*b){fprintf(stderr,"PWC buffer %d type %u\n",++nbuf,b->buffer->datas[0].type);}
static void st(void*u,enum pw_stream_state a,enum pw_stream_state b,const char*e){fprintf(stderr,"PWC state %s %s\n",pw_stream_state_as_string(b),e?e:"");}
int main(int c,char**v){pw_init(&c,&v);o=fopen("/tmp/frames","w");nb=atoi(v[2]);mf=atoi(v[3]);l=pw_main_loop_new(0);static struct pw_stream_events ev={PW_VERSION_STREAM_EVENTS,.state_changed=st,.param_changed=par,.process=proc,.add_buffer=addb};
 s=pw_stream_new_simple(pw_main_loop_get_loop(l),"rdcap",pw_properties_new(PW_KEY_MEDIA_TYPE,"Video",PW_KEY_MEDIA_CATEGORY,"Capture",PW_KEY_MEDIA_ROLE,"Screen",PW_KEY_TARGET_OBJECT,v[1],NULL),&ev,0);
 uint8_t x[1024];struct spa_pod_builder b=SPA_POD_BUILDER_INIT(x,sizeof x);const struct spa_pod*p=spa_pod_builder_add_object(&b,SPA_TYPE_OBJECT_Format,SPA_PARAM_EnumFormat,SPA_FORMAT_mediaType,SPA_POD_Id(SPA_MEDIA_TYPE_video),SPA_FORMAT_mediaSubtype,SPA_POD_Id(SPA_MEDIA_SUBTYPE_raw),SPA_FORMAT_VIDEO_format,SPA_POD_CHOICE_ENUM_Id(3,SPA_VIDEO_FORMAT_BGRA,SPA_VIDEO_FORMAT_BGRA,SPA_VIDEO_FORMAT_BGRx),SPA_FORMAT_VIDEO_size,SPA_POD_CHOICE_RANGE_Rectangle(&SPA_RECTANGLE(1920,1080),&SPA_RECTANGLE(1,1),&SPA_RECTANGLE(8192,8192)),SPA_FORMAT_VIDEO_framerate,SPA_POD_Fraction(&SPA_FRACTION(0,1)),SPA_FORMAT_VIDEO_maxFramerate,SPA_POD_CHOICE_RANGE_Fraction(&SPA_FRACTION(mf,1),&SPA_FRACTION(1,1),&SPA_FRACTION(1000,1)));
 pw_stream_connect(s,PW_DIRECTION_INPUT,PW_ID_ANY,PW_STREAM_FLAG_AUTOCONNECT|PW_STREAM_FLAG_MAP_BUFFERS,&p,1);pw_main_loop_run(l);}
