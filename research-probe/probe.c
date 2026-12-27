// Throwaway: prints what macOS's own calls say about a process. Not part of agentdeck.
#include <errno.h>
#include <fcntl.h>
#include <libproc.h>
#include <signal.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/ioctl.h>
#include <sys/proc_info.h>
#include <sys/stat.h>
#include <sys/sysctl.h>
#include <sys/types.h>
#include <sys/wait.h>
#include <time.h>
#include <unistd.h>
#include <util.h>

static void why(const char *what) {
  int e = errno;
  printf("    %-28s FAILED errno=%d (%s)\n", what, e, strerror(e));
}

static void args(int pid) {
  int mib[3] = {CTL_KERN, KERN_PROCARGS2, pid};
  size_t size = 0;
  errno = 0;
  if (sysctl(mib, 3, NULL, &size, NULL, 0) != 0) {
    why("KERN_PROCARGS2 (size)");
    return;
  }
  size_t asked = size;
  char *buf = calloc(1, size + 1);
  errno = 0;
  if (sysctl(mib, 3, buf, &size, NULL, 0) != 0) {
    why("KERN_PROCARGS2 (read)");
    free(buf);
    return;
  }
  int argc = 0;
  memcpy(&argc, buf, sizeof argc);
  char *p = buf + sizeof argc, *end = buf + size;
  printf("    %-28s size asked=%zu got=%zu argc=%d exec_path=\"%s\"\n", "KERN_PROCARGS2", asked, size, argc, p);
  p += strlen(p) + 1;
  while (p < end && *p == '\0') p++;
  printf("    %-28s", "  argv");
  for (int i = 0; i < argc && p < end; i++) {
    printf(" [%s]", p);
    p += strlen(p) + 1;
  }
  int env = 0;
  while (p < end && *p != '\0') {
    env++;
    p += strlen(p) + 1;
  }
  printf("\n    %-28s %d variables readable\n", "  environment", env);
  free(buf);
}

static void cwd(int pid) {
  struct proc_vnodepathinfo v;
  memset(&v, 0, sizeof v);
  errno = 0;
  int r = proc_pidinfo(pid, PROC_PIDVNODEPATHINFO, 0, &v, sizeof v);
  if (r != (int)sizeof v) {
    why("PIDVNODEPATHINFO (cwd)");
    return;
  }
  printf("    %-28s \"%s\" ino=%llu nlink=%u\n", "PIDVNODEPATHINFO (cwd)", v.pvi_cdir.vip_path,
         (unsigned long long)v.pvi_cdir.vip_vi.vi_stat.vst_ino, v.pvi_cdir.vip_vi.vi_stat.vst_nlink);
}

static void exe(int pid) {
  char path[PROC_PIDPATHINFO_MAXSIZE] = "";
  errno = 0;
  int r = proc_pidpath(pid, path, sizeof path);
  if (r <= 0) {
    why("proc_pidpath");
  } else {
    struct stat st;
    if (stat(path, &st) == 0)
      printf("    %-28s \"%s\" (file there now: ino=%llu)\n", "proc_pidpath", path, (unsigned long long)st.st_ino);
    else
      printf("    %-28s \"%s\" (no file there now)\n", "proc_pidpath", path);
  }
  struct proc_regionwithpathinfo rw;
  memset(&rw, 0, sizeof rw);
  errno = 0;
  r = proc_pidinfo(pid, PROC_PIDREGIONPATHINFO, 0, &rw, sizeof rw);
  if (r != (int)sizeof rw)
    why("PIDREGIONPATHINFO(0)");
  else
    printf("    %-28s \"%s\" running ino=%llu nlink=%u\n", "PIDREGIONPATHINFO(0)", rw.prp_vip.vip_path,
           (unsigned long long)rw.prp_vip.vip_vi.vi_stat.vst_ino, rw.prp_vip.vip_vi.vi_stat.vst_nlink);
}

static void info(int pid) {
  for (int arg = 0; arg < 2; arg++) {
    struct proc_bsdshortinfo s;
    memset(&s, 0, sizeof s);
    errno = 0;
    if (proc_pidinfo(pid, PROC_PIDT_SHORTBSDINFO, arg, &s, sizeof s) == (int)sizeof s)
      printf("    SHORTBSDINFO(arg=%d)          status=%u comm=\"%.16s\" pgid=%u ppid=%u uid=%u\n", arg, s.pbsi_status, s.pbsi_comm,
             s.pbsi_pgid, s.pbsi_ppid, s.pbsi_uid);
    else
      why(arg ? "SHORTBSDINFO(arg=1)" : "SHORTBSDINFO(arg=0)");
  }
  for (int arg = 0; arg < 2; arg++) {
    struct proc_bsdinfo b;
    memset(&b, 0, sizeof b);
    errno = 0;
    if (proc_pidinfo(pid, PROC_PIDTBSDINFO, arg, &b, sizeof b) == (int)sizeof b)
      printf("    TBSDINFO(arg=%d)              status=%u comm=\"%.16s\" name=\"%.32s\" tdev=0x%x tpgid=%u start=%llu\n", arg, b.pbi_status,
             b.pbi_comm, b.pbi_name, b.e_tdev, b.e_tpgid, (unsigned long long)b.pbi_start_tvsec);
    else
      why(arg ? "TBSDINFO(arg=1)" : "TBSDINFO(arg=0)");
  }
  struct kinfo_proc kp;
  size_t size = sizeof kp;
  int mib[4] = {CTL_KERN, KERN_PROC, KERN_PROC_PID, pid};
  memset(&kp, 0, sizeof kp);
  errno = 0;
  if (sysctl(mib, 4, &kp, &size, NULL, 0) != 0)
    why("sysctl KERN_PROC_PID");
  else if (size == 0)
    printf("    %-28s returned 0 bytes\n", "sysctl KERN_PROC_PID");
  else
    printf("    %-28s stat=%d comm=\"%.17s\"\n", "sysctl KERN_PROC_PID", kp.kp_proc.p_stat, kp.kp_proc.p_comm);
  char name[256] = "";
  errno = 0;
  if (proc_name(pid, name, sizeof name) > 0)
    printf("    %-28s \"%s\"\n", "proc_name", name);
  else
    why("proc_name");
  exe(pid);
  args(pid);
  cwd(pid);
  errno = 0;
  pid_t sid = getsid(pid);
  if (sid < 0)
    why("getsid");
  else
    printf("    %-28s %d\n", "getsid", sid);
  errno = 0;
  if (kill(pid, 0) != 0)
    why("kill(pid, 0)");
  else
    printf("    %-28s ok\n", "kill(pid, 0)");
}

static void fds(int pid) {
  struct proc_fdinfo list[256];
  errno = 0;
  int r = proc_pidinfo(pid, PROC_PIDLISTFDS, 0, list, sizeof list);
  if (r <= 0) {
    why("PIDLISTFDS");
    return;
  }
  for (int i = 0; i < r / (int)sizeof list[0]; i++) {
    if (list[i].proc_fdtype != PROX_FDTYPE_VNODE) {
      printf("    fd %d type %u\n", list[i].proc_fd, list[i].proc_fdtype);
      continue;
    }
    struct vnode_fdinfowithpath vi;
    errno = 0;
    if (proc_pidfdinfo(pid, list[i].proc_fd, PROC_PIDFDVNODEPATHINFO, &vi, sizeof vi) == (int)sizeof vi)
      printf("    fd %d \"%s\" rdev=0x%x\n", list[i].proc_fd, vi.pvip.vip_path, vi.pvip.vip_vi.vi_stat.vst_rdev);
    else
      printf("    fd %d vnode, but PIDFDVNODEPATHINFO: errno=%d (%s)\n", list[i].proc_fd, errno, strerror(errno));
  }
}

// Every pid with an open descriptor on the terminal whose device number is `rdev`.
static int holders(dev_t rdev, int print, int *seen, int *unreadable) {
  int n = proc_listallpids(NULL, 0) + 64, found = 0;
  int *pids = calloc(n, sizeof *pids);
  n = proc_listallpids(pids, n * (int)sizeof *pids);
  *seen = n;
  *unreadable = 0;
  for (int i = 0; i < n; i++) {
    int size = proc_pidinfo(pids[i], PROC_PIDLISTFDS, 0, NULL, 0);
    if (size <= 0) {
      (*unreadable)++;
      continue;
    }
    struct proc_fdinfo *list = malloc(size);
    int got = proc_pidinfo(pids[i], PROC_PIDLISTFDS, 0, list, size);
    for (int j = 0; j < got / (int)sizeof *list; j++) {
      struct vnode_fdinfo vi;
      if (list[j].proc_fdtype != PROX_FDTYPE_VNODE) continue;
      if (proc_pidfdinfo(pids[i], list[j].proc_fd, PROC_PIDFDVNODEINFO, &vi, sizeof vi) != (int)sizeof vi) continue;
      if (S_ISCHR(vi.pvi.vi_stat.vst_mode) && (dev_t)vi.pvi.vi_stat.vst_rdev == rdev) {
        if (print) printf("    pid %d holds it on fd %d\n", pids[i], list[j].proc_fd);
        found++;
        break;
      }
    }
    free(list);
  }
  free(pids);
  return found;
}

static void list_by_path(uint32_t type, uint32_t typeinfo, const char *path, const char *label) {
  int pids[4096];
  errno = 0;
  int r = proc_listpidspath(type, typeinfo, path, 0, pids, sizeof pids);
  if (r < 0) {
    why(label);
    return;
  }
  printf("    %-28s", label);
  for (int i = 0; i < r / (int)sizeof pids[0]; i++) printf(" %d", pids[i]);
  printf("\n");
}

static void tty(const char *path) {
  struct stat st;
  if (stat(path, &st) != 0) {
    why("stat tty");
    return;
  }
  int seen, unreadable;
  int found = holders(st.st_rdev, 1, &seen, &unreadable);
  printf("    descriptor scan: %d holders among %d processes, %d of them unreadable\n", found, seen, unreadable);
  list_by_path(PROC_ALL_PIDS, 0, path, "proc_listpidspath(all)");
  int pids[256];
  errno = 0;
  int r = proc_listpids(PROC_TTY_ONLY, (uint32_t)st.st_rdev, pids, sizeof pids);
  printf("    PROC_TTY_ONLY               ");
  for (int i = 0; i < r / (int)sizeof pids[0]; i++) printf(" %d", pids[i]);
  printf("\n");
}

static int by_value(const void *a, const void *b) {
  unsigned long long x = *(const unsigned long long *)a, y = *(const unsigned long long *)b;
  return (x > y) - (x < y);
}

#define COST(label, n, call)                                                                                      \
  do {                                                                                                            \
    unsigned long long *t = calloc(n, sizeof *t);                                                                 \
    for (int i_ = 0; i_ < (n); i_++) {                                                                            \
      unsigned long long s_ = clock_gettime_nsec_np(CLOCK_UPTIME_RAW);                                            \
      call;                                                                                                       \
      t[i_] = clock_gettime_nsec_np(CLOCK_UPTIME_RAW) - s_;                                                       \
    }                                                                                                             \
    qsort(t, n, sizeof *t, by_value);                                                                             \
    printf("    %-44s median %9.2f us   p99 %9.2f us   (n=%d)\n", label, t[(n) / 2] / 1000.0, t[(n)*99 / 100] / 1000.0, n); \
    free(t);                                                                                                      \
  } while (0)

static void cost(const char *self) {
  int master;
  char tname[128];
  pid_t pid = forkpty(&master, tname, NULL, NULL);
  if (pid == 0) {
    execl(self, "sleep", "sleep", "60", (char *)NULL);
    _exit(127);
  }
  sleep(1);
  struct stat st;
  stat(tname, &st);
  int seen, unreadable;
  holders(st.st_rdev, 0, &seen, &unreadable);
  printf("    %d processes, %d of them unreadable\n", seen, unreadable);
  struct proc_bsdshortinfo s;
  struct proc_bsdinfo b;
  struct proc_vnodepathinfo v;
  struct proc_regionwithpathinfo rw;
  static char path[PROC_PIDPATHINFO_MAXSIZE], big[1 << 20], host[256];
  static int pids[8192];
  int mib[3] = {CTL_KERN, KERN_PROCARGS2, pid};
  struct kinfo_proc kp;
  int kmib[4] = {CTL_KERN, KERN_PROC, KERN_PROC_PID, pid};
  COST("tcgetpgrp(master)", 5000, tcgetpgrp(master));
  COST("PIDT_SHORTBSDINFO", 5000, proc_pidinfo(pid, PROC_PIDT_SHORTBSDINFO, 0, &s, sizeof s));
  COST("PIDTBSDINFO", 5000, proc_pidinfo(pid, PROC_PIDTBSDINFO, 0, &b, sizeof b));
  COST("sysctl KERN_PROC_PID", 5000, { size_t z = sizeof kp; sysctl(kmib, 4, &kp, &z, NULL, 0); });
  COST("getsid", 5000, getsid(pid));
  COST("PIDVNODEPATHINFO (cwd)", 5000, proc_pidinfo(pid, PROC_PIDVNODEPATHINFO, 0, &v, sizeof v));
  COST("proc_pidpath", 5000, proc_pidpath(pid, path, sizeof path));
  COST("KERN_PROCARGS2, 1 MiB buffer", 5000, { size_t z = sizeof big; sysctl(mib, 3, big, &z, NULL, 0); });
  COST("PIDREGIONPATHINFO(0)", 2000, proc_pidinfo(pid, PROC_PIDREGIONPATHINFO, 0, &rw, sizeof rw));
  COST("gethostname", 5000, gethostname(host, sizeof host));
  COST("proc_listallpids", 1000, proc_listallpids(pids, sizeof pids));
  COST("getsid for every pid", 200, { int n = proc_listallpids(pids, sizeof pids); for (int i = 0; i < n; i++) getsid(pids[i]); });
  COST("descriptor scan for one terminal, all pids", 50, holders(st.st_rdev, 0, &seen, &unreadable));
  COST("proc_listpidspath(tty), all pids", 5, proc_listpidspath(PROC_ALL_PIDS, 0, tname, 0, pids, sizeof pids));
  COST("proc_listpidspath(exe), one process group", 50, proc_listpidspath(PROC_PGRP_ONLY, pid, path, 0, pids, sizeof pids));
  kill(pid, SIGKILL);
  waitpid(pid, NULL, 0);
}

int main(int argc, char **argv) {
  setvbuf(stdout, NULL, _IOLBF, 0);
  // `sleep` also when the first argument isn't a command, so a copy can stand in for an agent.
  const char *cmd = argc > 1 ? argv[1] : "sleep";
  int pid = argc > 2 ? atoi(argv[2]) : 0;
  if (!strcmp(cmd, "info")) info(pid);
  else if (!strcmp(cmd, "cwd")) cwd(pid);
  else if (!strcmp(cmd, "exe")) exe(pid);
  else if (!strcmp(cmd, "fds")) fds(pid);
  else if (!strcmp(cmd, "tty")) tty(argv[2]);
  else if (!strcmp(cmd, "bypath")) {
    list_by_path(PROC_ALL_PIDS, 0, argv[2], "proc_listpidspath(all)");
    if (argc > 3) list_by_path(PROC_PGRP_ONLY, atoi(argv[3]), argv[2], "proc_listpidspath(pgrp)");
  } else if (!strcmp(cmd, "cost")) cost(argv[0]);
  else if (!strcmp(cmd, "session")) {
    int mib[4] = {CTL_KERN, KERN_PROC, KERN_PROC_SESSION, pid};
    size_t size = 0;
    errno = 0;
    if (sysctl(mib, 4, NULL, &size, NULL, 0) != 0) why("sysctl KERN_PROC_SESSION");
    else printf("    sysctl KERN_PROC_SESSION: %zu bytes\n", size);
  } else if (!strcmp(cmd, "setsid")) {
    // A group's leader can't call setsid(2), and job control makes this one.
    if (getpgrp() == getpid() && fork() != 0) return 0;
    if (setsid() < 0) why("setsid");
    printf("CHILD %d\n", getpid());
    sleep(pid ? pid : 30);
  } else if (!strcmp(cmd, "devtty")) {
    int fd = open("/dev/tty", O_RDWR);
    printf("CHILD %d\n", getpid());
    if (fd >= 0) { close(0); close(1); close(2); }
    sleep(pid ? pid : 30);
  } else sleep(pid > 0 ? pid : 30);
  return 0;
}
