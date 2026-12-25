#define _GNU_SOURCE
#include <execinfo.h>
#include <signal.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/time.h>
#include <unistd.h>
#include <fcntl.h>
static int fd=-1;
static void on(int s){ void*b[81]; int n=backtrace(b+1,80); b[0]=(void*)(long)n; if(write(fd,b,(n+1)*8)<0)return; } /* One write, because threads take samples at the same time. */
__attribute__((constructor)) static void go(void){ const char*f=getenv("PROBNIK"); if(!f)return; void*b[4]; backtrace(b,4);
 fd=open(f,O_CREAT|O_TRUNC|O_WRONLY|O_APPEND|O_CLOEXEC,0600); char m[256]; snprintf(m,256,"%s.map",f); FILE*i=fopen("/proc/self/maps","r"),*o=fopen(m,"w"); char l[512]; while(fgets(l,512,i))fputs(l,o); fclose(i);fclose(o); unsetenv("LD_PRELOAD");
 struct sigaction a={0}; a.sa_handler=on; a.sa_flags=SA_RESTART; sigaction(SIGPROF,&a,0); struct itimerval t={{0,10000},{0,10000}}; setitimer(ITIMER_PROF,&t,0);}
