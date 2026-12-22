/* A slow disk for a program, as a library it is made to need: every fsync and fdatasync takes
 * SLOW_SYNC_MS milliseconds longer, as on a disk whose commit is that slow (the reference box's
 * gp3: 4 ms). And a sync stalls when the process is told to, as a development machine's disks do
 * while a build flushes: after a SIGUSR2, the process's next sync of a SQLite write-ahead log (a
 * file named `…-wal`: a commit of the store's, not a recording's write) takes SLOW_SYNC_STALL_MS
 * longer. Nothing else changes: the sync itself is still made.
 *
 * Both are given when it is built (-DSLOW_SYNC_MS=4 -DSLOW_SYNC_STALL_MS=6000), and the stall is
 * asked for by a signal, because `salsa serve` starts its edge with an environment of its own
 * (LD_PRELOAD and a variable reach the supervisor alone) and in a sandbox that opens no file of a
 * test's. burst.sh builds it and adds it to a copy of the salsa binary's needed libraries
 * (patchelf), so that every process of that copy has it.
 */
#define _GNU_SOURCE
#include <dlfcn.h>
#include <errno.h>
#include <signal.h>
#include <stdio.h>
#include <string.h>
#include <time.h>
#include <unistd.h>

static volatile sig_atomic_t stall;

static void asked(int signal) {
  (void)signal;
  stall = 1;
}

__attribute__((constructor)) static void listen_for_a_stall(void) {
  struct sigaction action = {.sa_handler = asked, .sa_flags = SA_RESTART};
  sigemptyset(&action.sa_mask);
  sigaction(SIGUSR2, &action, NULL);
}

static void nap(long ms) {
  struct timespec left = {ms / 1000, (ms % 1000) * 1000000L};
  while (nanosleep(&left, &left) == -1 && errno == EINTR) {
  }
}

/* Whether fd is a write-ahead log, by its name. */
static int is_wal(int fd) {
  char link[64], name[4096];
  snprintf(link, sizeof link, "/proc/self/fd/%d", fd);
  ssize_t n = readlink(link, name, sizeof name);
  return n >= 4 && memcmp(name + n - 4, "-wal", 4) == 0;
}

static void slow(int fd) {
  int saved = errno;
  /* Of the syncs that see it at once, one stalls. */
  if (stall && is_wal(fd) && __atomic_exchange_n(&stall, 0, __ATOMIC_SEQ_CST)) nap(SLOW_SYNC_STALL_MS);
  nap(SLOW_SYNC_MS);
  errno = saved;
}

int fsync(int fd) {
  static int (*real)(int);
  if (real == NULL) real = (int (*)(int))dlsym(RTLD_NEXT, "fsync");
  slow(fd);
  return real(fd);
}

int fdatasync(int fd) {
  static int (*real)(int);
  if (real == NULL) real = (int (*)(int))dlsym(RTLD_NEXT, "fdatasync");
  slow(fd);
  return real(fd);
}
