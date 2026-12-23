// SVT-AV1: enc_svt IN.yuv W H OUT.ivf OUT.csv key=value ... (svt_av1_enc_parse_parameter's names, as SvtAv1EncApp's)
// One frame sent, then its packet waited for (polled every 50 us, up to 3 s).
#include "common.h"
#include <svt-av1/EbSvtAv1Enc.h>
int main(int argc,char**argv){
  int w=atoi(argv[2]),h=atoi(argv[3]);
  FILE*in=fopen(argv[1],"rb"),*out=fopen(argv[4],"wb"),*csv=fopen(argv[5],"w");
  EbComponentType*hd; EbSvtAv1EncConfiguration cfg;
  double t0=now_us();
  if(svt_av1_enc_init_handle(&hd,&cfg)!=EB_ErrorNone){fprintf(stderr,"init_handle\n");return 1;}
  cfg.source_width=w;cfg.source_height=h;cfg.frame_rate_numerator=30;cfg.frame_rate_denominator=1;cfg.encoder_bit_depth=8;
  for(int i=6;i<argc;i++){char*e=strchr(argv[i],'=');if(!e)continue;*e=0;
    if(svt_av1_enc_parse_parameter(&cfg,argv[i],e+1)!=EB_ErrorNone){fprintf(stderr,"bad parameter %s=%s\n",argv[i],e+1);return 1;}}
  if(svt_av1_enc_set_parameter(hd,&cfg)!=EB_ErrorNone){fprintf(stderr,"set_parameter\n");return 1;}
  if(svt_av1_enc_init(hd)!=EB_ErrorNone){fprintf(stderr,"enc_init\n");return 1;}
  double init_us=now_us()-t0;
  ivf_header(out,"AV01",w,h); fprintf(csv,"frame,bytes,us,key,qp\n");
  uint8_t*buf=malloc((size_t)w*h*3/2); EbSvtIOFormat pic; memset(&pic,0,sizeof pic);
  pic.luma=buf;pic.cb=buf+(size_t)w*h;pic.cr=buf+(size_t)w*h*5/4;pic.y_stride=w;pic.cb_stride=w/2;pic.cr_stride=w/2;
  EbBufferHeaderType hdr; memset(&hdr,0,sizeof hdr); hdr.size=sizeof hdr; hdr.p_buffer=(uint8_t*)&pic; hdr.n_filled_len=w*h*3/2;
  int n=0,got=0,late=0;
  for(;fread(buf,1,(size_t)w*h*3/2,in)==(size_t)w*h*3/2;n++){
    hdr.pts=n; hdr.pic_type=EB_AV1_INVALID_PICTURE; hdr.flags=0;
    double t=now_us();
    svt_av1_enc_send_picture(hd,&hdr);
    EbBufferHeaderType*pkt=NULL; size_t bytes=0; int key=0,qp=0,have=0;
    while(now_us()-t<3e6){
      EbErrorType r=svt_av1_enc_get_packet(hd,&pkt,0);
      if(r==EB_ErrorNone&&pkt){ ivf_frame(out,pkt->pts,pkt->p_buffer,pkt->n_filled_len); bytes+=pkt->n_filled_len;
        key|=pkt->pic_type==EB_AV1_KEY_PICTURE; qp=pkt->qp; svt_av1_enc_release_out_buffer(&pkt); got++; have=1; if(got>=n+1)break; }
      else { struct timespec ts={0,50000}; nanosleep(&ts,NULL); }
    }
    if(!have)late++;
    fprintf(csv,"%d,%zu,%.0f,%d,%d\n",n,bytes,now_us()-t,key,qp);
  }
  EbBufferHeaderType eos; memset(&eos,0,sizeof eos); eos.size=sizeof eos; eos.flags=EB_BUFFERFLAG_EOS; svt_av1_enc_send_picture(hd,&eos);
  for(;;){EbBufferHeaderType*pkt=NULL; EbErrorType r=svt_av1_enc_get_packet(hd,&pkt,1); if(r!=EB_ErrorNone||!pkt)break;
    int e=pkt->flags&EB_BUFFERFLAG_EOS; if(pkt->n_filled_len){ivf_frame(out,pkt->pts,pkt->p_buffer,pkt->n_filled_len);got++;} svt_av1_enc_release_out_buffer(&pkt); if(e)break;}
  fprintf(stderr,"init_us=%.0f frames=%d packets=%d frames_with_no_packet_in_3s=%d cpu_ms=%.0f maxrss_kb=%ld\n",init_us,n,got,late,cpu_ms(),maxrss_kb());
  svt_av1_enc_deinit(hd); svt_av1_enc_deinit_handle(hd); return 0;
}
