#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <stdint.h>
#include <time.h>
#include <sys/resource.h>
static double now_us(void){struct timespec t;clock_gettime(CLOCK_MONOTONIC,&t);return t.tv_sec*1e6+t.tv_nsec/1e3;}
static double cpu_ms(void){struct timespec t;clock_gettime(CLOCK_PROCESS_CPUTIME_ID,&t);return t.tv_sec*1e3+t.tv_nsec/1e6;}
/* VmHWM, this program's own peak: ru_maxrss carries the parent's over exec. */
static long maxrss_kb(void){FILE*f=fopen("/proc/self/status","r");char l[256];long v=0;while(f&&fgets(l,sizeof l,f))if(!strncmp(l,"VmHWM:",6))v=atol(l+6);if(f)fclose(f);return v;}
static const char* opt(int argc,char**argv,const char*k,const char*d){size_t n=strlen(k);for(int i=1;i<argc;i++)if(!strncmp(argv[i],k,n)&&argv[i][n]=='=')return argv[i]+n+1;return d;}
static int opti(int argc,char**argv,const char*k,int d){const char*v=opt(argc,argv,k,NULL);return v?atoi(v):d;}
static void le16(FILE*f,unsigned v){fputc(v&255,f);fputc(v>>8&255,f);}
static void le32(FILE*f,unsigned v){le16(f,v&65535);le16(f,v>>16);}
static void ivf_header(FILE*f,const char*fourcc,int w,int h){fwrite("DKIF",1,4,f);le16(f,0);le16(f,32);fwrite(fourcc,1,4,f);le16(f,w);le16(f,h);le32(f,30);le32(f,1);le32(f,0);le32(f,0);}
static void ivf_frame(FILE*f,uint64_t pts,const void*d,size_t n){le32(f,n);le32(f,pts&0xffffffff);le32(f,pts>>32);fwrite(d,1,n,f);}
