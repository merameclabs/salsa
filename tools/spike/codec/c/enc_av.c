// libaom (-DUSE_AOM) or libvpx (VP8/VP9) in real-time mode: one frame in, one frame out.
// enc IN.yuv W H OUT.ivf OUT.csv [codec=vp9|vp8] cpu=N threads=N [bitrate=KBPS | q=0..63] screen=0|1
//     palette=0|1 intrabc=0|1 tl=1|2|3 aq=N keyat=N(force a key frame at frame N) lean=1 (WebRTC-like tool cuts)
//     rate2=KBPS,at=N (retarget the bitrate at frame N, no key frame)
#include "common.h"
#ifdef USE_AOM
#include <aom/aom_encoder.h>
#include <aom/aomcx.h>
#include <aom/aom.h>
#define P(x) aom_##x
#define PU(x) AOM_##x
#else
#include <vpx/vpx_encoder.h>
#include <vpx/vp8cx.h>
#include <vpx/vp8.h>
#define P(x) vpx_##x
#define PU(x) VPX_##x
#endif
#define CTL(id,v) do{ if(P(codec_control)(&c,id,v)) fprintf(stderr,"control %s failed: %s\n",#id,P(codec_error)(&c)); }while(0)
int main(int argc,char**argv){
  if(argc<6){fprintf(stderr,"usage\n");return 2;}
  int w=atoi(argv[2]),h=atoi(argv[3]);
  int cpu=opti(argc,argv,"cpu",9),threads=opti(argc,argv,"threads",1),bitrate=opti(argc,argv,"bitrate",0),q=opti(argc,argv,"q",-1);
  int screen=opti(argc,argv,"screen",1),palette=opti(argc,argv,"palette",1),intrabc=opti(argc,argv,"intrabc",0),tl=opti(argc,argv,"tl",1);
  int aq=opti(argc,argv,"aq",3),keyat=opti(argc,argv,"keyat",-1),lean=opti(argc,argv,"lean",1);
  int rate2=opti(argc,argv,"rate2",0),at=opti(argc,argv,"at",-1),fq=opti(argc,argv,"fq",-1),fqat=opti(argc,argv,"fqat",0);
  const char*codec=opt(argc,argv,"codec","vp9"); const char*recon=opt(argc,argv,"recon",NULL); int active=opti(argc,argv,"active",0);
  int mc=(w+15)/16,mr=(h+15)/16; unsigned char*amap=malloc(mc*mr),*prev=calloc(1,(size_t)w*h*3/2),*curf=malloc((size_t)w*h*3/2);
  FILE*in=fopen(argv[1],"rb"),*out=fopen(argv[4],"wb"),*csv=fopen(argv[5],"w");
#ifdef USE_AOM
  aom_codec_iface_t*iface=aom_codec_av1_cx(); const char*fourcc="AV01"; (void)codec;
  aom_codec_enc_cfg_t cfg; aom_codec_enc_config_default(iface,&cfg,AOM_USAGE_REALTIME);
#else
  int vp8=!strcmp(codec,"vp8");
  vpx_codec_iface_t*iface=vp8?vpx_codec_vp8_cx():vpx_codec_vp9_cx(); const char*fourcc=vp8?"VP80":"VP90";
  vpx_codec_enc_cfg_t cfg; vpx_codec_enc_config_default(iface,&cfg,0);
#endif
  cfg.g_w=w;cfg.g_h=h;cfg.g_timebase.num=1;cfg.g_timebase.den=30;cfg.g_threads=threads;
  cfg.g_lag_in_frames=0;cfg.g_error_resilient=0;cfg.g_pass=PU(RC_ONE_PASS);
  cfg.rc_end_usage=PU(CBR);cfg.kf_mode=PU(KF_DISABLED);cfg.rc_dropframe_thresh=0;
  cfg.rc_target_bitrate=bitrate>0?bitrate:4000;
  cfg.rc_undershoot_pct=50;cfg.rc_overshoot_pct=50;cfg.rc_buf_initial_sz=600;cfg.rc_buf_optimal_sz=600;cfg.rc_buf_sz=1000;
  cfg.rc_min_quantizer=q>=0?q:2;cfg.rc_max_quantizer=q>=0?q:63;
#ifdef USE_AOM
  cfg.rc_resize_mode=0;
#else
  cfg.rc_resize_allowed=0;
#endif
#ifndef USE_AOM
  if(tl>1){ // L1T2 / L1T3, as vpx's examples set them
    cfg.ts_number_layers=tl;cfg.temporal_layering_mode=tl==2?VP9E_TEMPORAL_LAYERING_MODE_0101:VP9E_TEMPORAL_LAYERING_MODE_0212;
    if(tl==2){cfg.ts_rate_decimator[0]=2;cfg.ts_rate_decimator[1]=1;cfg.ts_periodicity=2;cfg.ts_layer_id[0]=0;cfg.ts_layer_id[1]=1;
      cfg.ts_target_bitrate[0]=cfg.layer_target_bitrate[0]=cfg.rc_target_bitrate*6/10;cfg.ts_target_bitrate[1]=cfg.layer_target_bitrate[1]=cfg.rc_target_bitrate;}
    else{cfg.ts_rate_decimator[0]=4;cfg.ts_rate_decimator[1]=2;cfg.ts_rate_decimator[2]=1;cfg.ts_periodicity=4;
      cfg.ts_layer_id[0]=0;cfg.ts_layer_id[1]=2;cfg.ts_layer_id[2]=1;cfg.ts_layer_id[3]=2;
      cfg.ts_target_bitrate[0]=cfg.layer_target_bitrate[0]=cfg.rc_target_bitrate*5/10;cfg.ts_target_bitrate[1]=cfg.layer_target_bitrate[1]=cfg.rc_target_bitrate*7/10;cfg.ts_target_bitrate[2]=cfg.layer_target_bitrate[2]=cfg.rc_target_bitrate;}
    cfg.ss_number_layers=1; cfg.g_error_resilient=1; /* as WebRTC's VP9 with layers: a dropped frame must not carry the entropy context */
  }
#endif
  P(codec_ctx_t) c; double t0=now_us();
  if(P(codec_enc_init)(&c,iface,&cfg,0)){fprintf(stderr,"init: %s\n",P(codec_error)(&c));return 1;}
#ifdef USE_AOM
  CTL(AOME_SET_CPUUSED,cpu);
  CTL(AV1E_SET_AQ_MODE,aq);
  CTL(AV1E_SET_TUNE_CONTENT,screen?AOM_CONTENT_SCREEN:AOM_CONTENT_DEFAULT);
  CTL(AV1E_SET_ENABLE_PALETTE,palette);
  CTL(AV1E_SET_ENABLE_INTRABC,intrabc);
  CTL(AV1E_SET_ROW_MT,1);
  CTL(AV1E_SET_COLOR_RANGE,1);
  CTL(AV1E_SET_ENABLE_CDEF,1);
  CTL(AV1E_SET_ENABLE_TPL_MODEL,0);
  CTL(AV1E_SET_DELTAQ_MODE,0);
  CTL(AV1E_SET_ENABLE_ORDER_HINT,0);
  CTL(AOME_SET_MAX_INTRA_BITRATE_PCT,300);
  CTL(AV1E_SET_COEFF_COST_UPD_FREQ,3);CTL(AV1E_SET_MODE_COST_UPD_FREQ,3);CTL(AV1E_SET_MV_COST_UPD_FREQ,3);
  if(lean){ // the tool cuts WebRTC's libaom_av1_encoder.cc makes
    CTL(AV1E_SET_ENABLE_OBMC,0);CTL(AV1E_SET_NOISE_SENSITIVITY,0);CTL(AV1E_SET_ENABLE_WARPED_MOTION,0);
    CTL(AV1E_SET_ENABLE_GLOBAL_MOTION,0);CTL(AV1E_SET_ENABLE_REF_FRAME_MVS,0);CTL(AV1E_SET_ENABLE_CFL_INTRA,0);
    CTL(AV1E_SET_ENABLE_SMOOTH_INTRA,0);CTL(AV1E_SET_ENABLE_ANGLE_DELTA,0);CTL(AV1E_SET_ENABLE_FILTER_INTRA,0);
    CTL(AV1E_SET_INTRA_DEFAULT_TX_ONLY,1);CTL(AV1E_SET_DISABLE_TRELLIS_QUANT,1);CTL(AV1E_SET_ENABLE_DIST_WTD_COMP,0);
    CTL(AV1E_SET_ENABLE_DIFF_WTD_COMP,0);CTL(AV1E_SET_ENABLE_DUAL_FILTER,0);CTL(AV1E_SET_ENABLE_INTERINTRA_COMP,0);
    CTL(AV1E_SET_ENABLE_INTERINTRA_WEDGE,0);CTL(AV1E_SET_ENABLE_INTRA_EDGE_FILTER,0);CTL(AV1E_SET_ENABLE_MASKED_COMP,0);
    CTL(AV1E_SET_ENABLE_PAETH_INTRA,0);CTL(AV1E_SET_ENABLE_QM,0);CTL(AV1E_SET_ENABLE_RECT_PARTITIONS,0);
    CTL(AV1E_SET_ENABLE_RESTORATION,0);CTL(AV1E_SET_ENABLE_SMOOTH_INTERINTRA,0);CTL(AV1E_SET_ENABLE_TX64,0);
    CTL(AV1E_SET_MAX_REFERENCE_FRAMES,3);
  }
  if(tl>1){ aom_svc_params_t sp; memset(&sp,0,sizeof sp); sp.number_spatial_layers=1;sp.number_temporal_layers=tl;
    for(int i=0;i<tl;i++){sp.max_quantizers[i]=cfg.rc_max_quantizer;sp.min_quantizers[i]=cfg.rc_min_quantizer;}
    sp.scaling_factor_num[0]=sp.scaling_factor_den[0]=1;
    if(tl==2){sp.framerate_factor[0]=2;sp.framerate_factor[1]=1;sp.layer_target_bitrate[0]=cfg.rc_target_bitrate*6/10;sp.layer_target_bitrate[1]=cfg.rc_target_bitrate;}
    else{sp.framerate_factor[0]=4;sp.framerate_factor[1]=2;sp.framerate_factor[2]=1;sp.layer_target_bitrate[0]=cfg.rc_target_bitrate*5/10;sp.layer_target_bitrate[1]=cfg.rc_target_bitrate*7/10;sp.layer_target_bitrate[2]=cfg.rc_target_bitrate;}
    CTL(AV1E_SET_SVC_PARAMS,&sp); }
#else
  if(tl>1&&!vp8){ vpx_svc_extra_cfg_t sp; memset(&sp,0,sizeof sp); for(int i=0;i<tl;i++){sp.max_quantizers[i]=cfg.rc_max_quantizer;sp.min_quantizers[i]=cfg.rc_min_quantizer;}
    sp.scaling_factor_num[0]=sp.scaling_factor_den[0]=1; CTL(VP9E_SET_SVC,1); CTL(VP9E_SET_SVC_PARAMETERS,&sp); }
  CTL(VP8E_SET_CPUUSED,vp8?-cpu:cpu);
  CTL(VP8E_SET_STATIC_THRESHOLD,1);
  CTL(VP8E_SET_MAX_INTRA_BITRATE_PCT,300);
  if(vp8){ CTL(VP8E_SET_SCREEN_CONTENT_MODE,screen); CTL(VP8E_SET_NOISE_SENSITIVITY,0); CTL(VP8E_SET_TOKEN_PARTITIONS,threads>1?VP8_FOUR_TOKENPARTITION:VP8_ONE_TOKENPARTITION); }
  else { CTL(VP9E_SET_TUNE_CONTENT,screen?VP9E_CONTENT_SCREEN:VP9E_CONTENT_DEFAULT); CTL(VP9E_SET_AQ_MODE,aq); CTL(VP9E_SET_ROW_MT,1);
    CTL(VP9E_SET_TILE_COLUMNS,threads>1?2:0); CTL(VP9E_SET_NOISE_SENSITIVITY,0); CTL(VP9E_SET_COLOR_RANGE,1); CTL(VP9E_SET_FRAME_PARALLEL_DECODING,0); }
#endif
  double init_us=now_us()-t0;
  P(image_t) img; P(img_alloc)(&img,PU(IMG_FMT_I420),w,h,1);
  ivf_header(out,fourcc,w,h); fprintf(csv,"frame,bytes,us,key,qp\n");
  int n=0;
  for(;;n++){
    int ok=1;
    if(fread(curf,1,(size_t)w*h*3/2,in)!=(size_t)w*h*3/2)break;
    { const unsigned char*q=curf; for(int p=0;p<3;p++){int pw=p?w/2:w,ph=p?h/2:h;for(int y=0;y<ph;y++){memcpy(img.planes[p]+(size_t)y*img.stride[p],q,pw);q+=pw;}} }
    (void)ok;
    int flags=(n==keyat)?PU(EFLAG_FORCE_KF):0;
    double t=now_us();
    if(active&&n>0){ // the blocks that changed since the last frame (the time to find them is counted)
      memset(amap,0,mc*mr);
      for(int y=0;y<h;y++){ const unsigned char*a=curf+(size_t)y*w,*b=prev+(size_t)y*w; if(!memcmp(a,b,w))continue; for(int bx=0;bx<mc;bx++){int x0=bx*16,x1=x0+16>w?w:x0+16; if(memcmp(a+x0,b+x0,x1-x0))amap[(y/16)*mc+bx]=1;} }
      for(int pl=0;pl<2;pl++) for(int y=0;y<h/2;y++){ const unsigned char*a=curf+(size_t)w*h+(size_t)pl*(w/2)*(h/2)+(size_t)y*(w/2),*b=prev+(a-curf); if(!memcmp(a,b,w/2))continue; for(int bx=0;bx<mc;bx++){int x0=bx*8,x1=x0+8>w/2?w/2:x0+8; if(memcmp(a+x0,b+x0,x1-x0))amap[(y/8)*mc+bx]=1;} }
      P(active_map_t) am={amap,mr,mc};
#ifdef USE_AOM
      CTL(AOME_SET_ACTIVEMAP,&am);
#else
      CTL(VP8E_SET_ACTIVEMAP,&am);
#endif
    }
    if(active)memcpy(prev,curf,(size_t)w*h*3/2);
    if(n==at&&rate2>0){ cfg.rc_target_bitrate=rate2; if(P(codec_enc_config_set)(&c,&cfg)) fprintf(stderr,"config_set: %s\n",P(codec_error)(&c)); }
#ifdef USE_AOM
    if(fq>=0&&n>=fqat){ CTL(AV1E_SET_QUANTIZER_ONE_PASS,fq+(n%2)*20); } // per-frame qindex (0..255), alternating to show it takes
    if(tl>1){ // slot 0 is the base layer's, slot 1 the middle layer's
      aom_svc_layer_id_t id={0,0}; aom_svc_ref_frame_config_t rf; memset(&rf,0,sizeof rf);
      int tid = tl==2 ? (n&1) : ((n&3)==0?0:(n&3)==2?1:2); id.temporal_layer_id=tid;
      for(int i=0;i<7;i++)rf.ref_idx[i]=0; rf.reference[0]=1; // LAST only
      if(tid==0)rf.refresh[0]=1; else if(tl==3&&tid==1)rf.refresh[1]=1; else if(tl==3&&(n&3)==3)rf.ref_idx[0]=1;
      CTL(AV1E_SET_SVC_LAYER_ID,&id); CTL(AV1E_SET_SVC_REF_FRAME_CONFIG,&rf); }
    if(P(codec_encode)(&c,&img,n,1,flags)){fprintf(stderr,"encode: %s\n",P(codec_error)(&c));return 1;}
#else
    if(fq>=0&&n>=fqat&&!vp8){ CTL(VP9E_SET_QUANTIZER_ONE_PASS,fq+(n%2)*20); }
    if(P(codec_encode)(&c,&img,n,1,flags,VPX_DL_REALTIME)){fprintf(stderr,"encode: %s\n",P(codec_error)(&c));return 1;}
#endif
    P(codec_iter_t) it=NULL; const P(codec_cx_pkt_t)*pkt; size_t bytes=0; int key=0;
    while((pkt=P(codec_get_cx_data)(&c,&it))) if(pkt->kind==PU(CODEC_CX_FRAME_PKT)){
      ivf_frame(out,n,pkt->data.frame.buf,pkt->data.frame.sz); bytes+=pkt->data.frame.sz; key|=!!(pkt->data.frame.flags&PU(FRAME_IS_KEY)); }
    double us=now_us()-t; int lq=0;
#ifdef USE_AOM
    P(codec_control)(&c,AOME_GET_LAST_QUANTIZER,&lq);
#else
    P(codec_control)(&c,VP8E_GET_LAST_QUANTIZER,&lq);
#endif
    fprintf(csv,"%d,%zu,%.0f,%d,%d\n",n,bytes,us,key,lq);
  }
  if(recon){ FILE*rf=fopen(recon,"wb"); P(image_t)*ri=NULL;
#ifdef USE_AOM
    aom_image_t im2; memset(&im2,0,sizeof im2); if(aom_codec_control(&c,AV1_GET_NEW_FRAME_IMAGE,&im2))fprintf(stderr,"get_new_frame_image: %s\n",aom_codec_error(&c)); else ri=&im2;
#else
    vp9_ref_frame_t r9; memset(&r9,0,sizeof r9); r9.idx=0; if(vpx_codec_control(&c,VP9_GET_REFERENCE,&r9))fprintf(stderr,"get_reference: %s\n",vpx_codec_error(&c)); else ri=&r9.img;
#endif
    if(ri) for(int p=0;p<3;p++){int pw=p?w/2:w,ph=p?h/2:h;for(int y=0;y<ph;y++)fwrite(ri->planes[p]+(size_t)y*ri->stride[p],1,pw,rf);}
    fclose(rf); }
  fprintf(stderr,"init_us=%.0f frames=%d cpu_ms=%.0f maxrss_kb=%ld\n",init_us,n,cpu_ms(),maxrss_kb());
  P(codec_destroy)(&c); return 0;
}
