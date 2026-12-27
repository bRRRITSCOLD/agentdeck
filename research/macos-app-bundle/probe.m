// Throwaway: measures what docs/research/macos-app-bundle.md reports. Never merged.
#import <AppKit/AppKit.h>
#import <Security/Security.h>
#import <ServiceManagement/ServiceManagement.h>
#import <UserNotifications/UserNotifications.h>
#include <crt_externs.h>
#include <dirent.h>
#include <dlfcn.h>
#include <libproc.h>
#include <mach/mach.h>
#include <spawn.h>
#include <sys/resource.h>
#include <sys/wait.h>
#include <util.h>

#ifndef BUILD
#define BUILD 1
#endif
__attribute__((used)) static const char build_mark[] = "probe-build-" "0" ;
__attribute__((used)) static const int build_number = BUILD;

static FILE *out;
#define P(...) do { fprintf(out, __VA_ARGS__); fflush(out); } while (0)

static pid_t responsible(pid_t pid) {
  static pid_t (*f)(pid_t);
  if (!f) f = (pid_t(*)(pid_t))dlsym(RTLD_DEFAULT, "responsibility_get_pid_responsible_for_pid");
  return f ? f(pid) : -2;
}
static const char *path_of(pid_t pid) {
  static char buf[PROC_PIDPATHINFO_MAXSIZE];
  if (pid <= 0 || proc_pidpath(pid, buf, sizeof buf) <= 0) return "(gone)";
  return buf;
}
static void suppression(const char *who) {
  integer_t info[16] = {0};
  mach_msg_type_number_t count = 16;
  boolean_t def = FALSE;
  kern_return_t kr = task_policy_get(mach_task_self(), 3 /* TASK_SUPPRESSION_POLICY */, info, &count, &def);
  struct timespec a, b;
  clock_gettime(CLOCK_MONOTONIC, &a);
  for (int i = 0; i < 20; i++) usleep(10000);
  clock_gettime(CLOCK_MONOTONIC, &b);
  double ms = (b.tv_sec - a.tv_sec) * 1e3 + (b.tv_nsec - a.tv_nsec) / 1e6;
  P("  [%s] suppression kr=%d active=%d timer=%d role=%d; 20 sleeps of 10 ms took %.0f ms\n", who, kr,
    info[0], info[2], getpriority(6 /* PRIO_DARWIN_ROLE */, 0), ms);
}
static void facts(const char *label) {
  struct rlimit f, p;
  getrlimit(RLIMIT_NOFILE, &f);
  getrlimit(RLIMIT_NPROC, &p);
  char cwd[1024] = "?";
  getcwd(cwd, sizeof cwd);
  pid_t r = responsible(getpid());
  P("[%s] build=%d pid=%d ppid=%d pgid=%d sid=%d\n", label, build_number, getpid(), getppid(), getpgrp(), getsid(0));
  P("  responsible pid=%d %s\n", r, r == getpid() ? "(itself)" : path_of(r));
  P("  cwd=%s nofile=%llu/%llu nproc=%llu/%llu nice=%d\n", cwd, f.rlim_cur, f.rlim_max, p.rlim_cur, p.rlim_max,
    getpriority(PRIO_PROCESS, 0));
  P("  PATH=%s\n  names:", getenv("PATH") ?: "(unset)");
  int n = 0;
  for (char **e = *_NSGetEnviron(); *e; e++, n++)
    if (n < 40) P(" %.*s", (int)strcspn(*e, "="), *e);
  P(" (%d)\n", n);
}
static void list_documents(const char *label) {
  // In a child, killed after 8 s: a pending prompt blocks opendir.
  pid_t kid = fork();
  if (kid == 0) {
    char p[1024];
    snprintf(p, sizeof p, "%s/Documents", getenv("HOME") ?: "/Users/runner");
    DIR *d = opendir(p);
    if (!d) _exit(errno);
    errno = 0;
    readdir(d);
    _exit(errno);
  }
  int st = 0;
  for (int i = 0; i < 80; i++) {
    if (waitpid(kid, &st, WNOHANG) == kid) {
      P("  [%s] opendir ~/Documents: %s\n", label, WEXITSTATUS(st) ? strerror(WEXITSTATUS(st)) : "ok");
      return;
    }
    usleep(100000);
  }
  kill(kid, SIGKILL);
  waitpid(kid, &st, 0);
  P("  [%s] opendir ~/Documents: no answer in 8 s\n", label);
}

static pid_t spawn_self(NSString *dir, const char *name, bool disclaim) {
  posix_spawnattr_t attr;
  posix_spawnattr_init(&attr);
  posix_spawnattr_setflags(&attr, POSIX_SPAWN_SETPGROUP); // as Rust's process_group(0)
  posix_spawnattr_setpgroup(&attr, 0);
  if (disclaim) {
    int (*f)(posix_spawnattr_t *, int) = (int (*)(posix_spawnattr_t *, int))dlsym(RTLD_DEFAULT, "responsibility_spawnattrs_setdisclaim");
    P("  disclaim symbol %s rc=%d\n", f ? "found" : "missing", f ? f(&attr, 1) : -1);
  }
  const char *self = [[NSBundle mainBundle].executablePath fileSystemRepresentation];
  char *argv[] = {(char *)self, "daemon", (char *)dir.fileSystemRepresentation, (char *)name, NULL};
  pid_t pid = -1;
  int rc = posix_spawn(&pid, self, NULL, &attr, argv, *_NSGetEnviron());
  P("  spawned %s rc=%d pid=%d\n", name, rc, pid);
  return pid;
}

static void notifications(UNAuthorizationOptions opts) {
  @try {
    UNUserNotificationCenter *c = [UNUserNotificationCenter currentNotificationCenter];
    dispatch_semaphore_t s = dispatch_semaphore_create(0);
    void (^settings)(const char *) = ^(const char *when) {
      [c getNotificationSettingsWithCompletionHandler:^(UNNotificationSettings *x) {
        P("  UN settings %s: status=%ld alert=%ld center=%ld\n", when, (long)x.authorizationStatus, (long)x.alertSetting,
          (long)x.notificationCenterSetting);
        dispatch_semaphore_signal(s);
      }];
      if (dispatch_semaphore_wait(s, dispatch_time(DISPATCH_TIME_NOW, 8 * NSEC_PER_SEC))) P("  UN settings %s: no answer\n", when);
    };
    settings("before");
    if (opts == 0) return;
    [c requestAuthorizationWithOptions:opts completionHandler:^(BOOL ok, NSError *e) {
      P("  UN request opts=%lu: granted=%d error=%s\n", (unsigned long)opts, ok, e.description.UTF8String ?: "none");
      dispatch_semaphore_signal(s);
    }];
    if (dispatch_semaphore_wait(s, dispatch_time(DISPATCH_TIME_NOW, 8 * NSEC_PER_SEC))) P("  UN request: no answer in 8 s\n");
    settings("after");
    UNMutableNotificationContent *n = [UNMutableNotificationContent new];
    n.title = @"probe";
    [c addNotificationRequest:[UNNotificationRequest requestWithIdentifier:@"p" content:n trigger:nil]
        withCompletionHandler:^(NSError *e) {
          P("  UN add: error=%s\n", e.description.UTF8String ?: "none");
          dispatch_semaphore_signal(s);
        }];
    if (dispatch_semaphore_wait(s, dispatch_time(DISPATCH_TIME_NOW, 8 * NSEC_PER_SEC))) P("  UN add: no answer in 8 s\n");
  } @catch (NSException *e) {
    P("  UN exception: %s: %s\n", e.name.UTF8String, e.reason.UTF8String);
  }
}

static void st(const char *op, OSStatus s) {
  NSString *m = CFBridgingRelease(SecCopyErrorMessageString(s, NULL));
  P("%s=%d (%s)\n", op, (int)s, m.UTF8String ?: "");
}
#pragma clang diagnostic ignored "-Wdeprecated-declarations"
static int keychain(const char *op, const char *path) { // the calls security-framework's passwords.rs makes
  SecKeychainSetUserInteractionAllowed(false);
  SecKeychainRef kc = NULL;
  if (!strcmp(path, "user-domain")) st("  copy user default", SecKeychainCopyDomainDefault(kSecPreferencesDomainUser, &kc));
  else st("  open", SecKeychainOpen(path, &kc));
  char where[1024]; UInt32 len = sizeof where;
  if (kc && SecKeychainGetPath(kc, &len, where) == 0) P("  keychain %s\n", where);
  const char *svc = "agentdeck-probe", *acct = "github.com/probe";
  UInt32 n = 0; void *data = NULL; SecKeychainItemRef item = NULL;
  if (!strcmp(op, "add")) {
    st("  add", SecKeychainAddGenericPassword(kc, strlen(svc), svc, strlen(acct), acct, 5, "one-1", NULL));
  } else if (!strcmp(op, "get")) {
    OSStatus s = SecKeychainFindGenericPassword(kc, strlen(svc), svc, strlen(acct), acct, &n, &data, NULL);
    st("  get", s);
    if (!s) P("  value %.*s\n", (int)n, (char *)data);
  } else if (!strcmp(op, "update")) { // find without reading the secret, then replace it
    st("  find (no secret)", SecKeychainFindGenericPassword(kc, strlen(svc), svc, strlen(acct), acct, NULL, NULL, &item));
    if (item) st("  update", SecKeychainItemModifyAttributesAndData(item, NULL, 5, "two-2"));
  } else if (!strcmp(op, "delete")) {
    NSDictionary *q = @{(id)kSecClass : (id)kSecClassGenericPassword, (id)kSecAttrService : @(svc), (id)kSecAttrAccount : @(acct),
                        (id)kSecMatchSearchList : @[ (__bridge id)kc ]};
    st("  delete", SecItemDelete((CFDictionaryRef)q));
  } else if (!strcmp(op, "list")) {
    NSDictionary *q = @{(id)kSecClass : (id)kSecClassGenericPassword, (id)kSecAttrService : @(svc), (id)kSecMatchLimit : (id)kSecMatchLimitAll,
                        (id)kSecReturnAttributes : @YES, (id)kSecMatchSearchList : @[ (__bridge id)kc ]};
    CFTypeRef r = NULL;
    st("  list attributes", SecItemCopyMatching((CFDictionaryRef)q, &r));
    if (r) P("  found %lu\n", (unsigned long)CFArrayGetCount(r));
  }
  return 0;
}
static void data_protection(void) {
  NSDictionary *a = @{(id)kSecClass : (id)kSecClassGenericPassword, (id)kSecAttrService : @"agentdeck-probe", (id)kSecAttrAccount : @"dp",
                      (id)kSecValueData : [@"x" dataUsingEncoding:NSUTF8StringEncoding], (id)kSecUseDataProtectionKeychain : @YES};
  st("  data protection SecItemAdd", SecItemAdd((CFDictionaryRef)a, NULL));
}

static void daemon_mode(const char *name) {
  bool parent_gone = false;
  facts(name);
  P("  parent alive: "); list_documents(name);
  for (int i = 0; i < 15 && !(parent_gone = getppid() == 1); i++) { suppression(name); sleep(3); }
  sleep(2);
  P("%s", parent_gone ? "-- the parent has exited\n" : "-- the parent still runs\n");
  facts(name);
  int master;
  pid_t kid = forkpty(&master, NULL, NULL, NULL); // a pane: new session, controlling terminal
  if (kid == 0) {
    facts("pane child");
    list_documents("pane child");
    _exit(0);
  }
  char buf[256];
  while (read(master, buf, sizeof buf) > 0) {}
  waitpid(kid, NULL, 0);
  for (int i = 0; i < 3; i++) { suppression(name); sleep(3); }
  P("-- done\n");
}

int main(int argc, char **argv) {
  @autoreleasepool {
    const char *mode = argc > 1 ? argv[1] : "facts";
    NSString *dir = argc > 2 ? @(argv[2]) : @"/tmp";
    const char *name = argc > 3 ? argv[3] : "x";
    out = stdout;
    if (!strcmp(mode, "kc")) return keychain(argv[2], argv[3]);
    if (!strcmp(mode, "dp")) { data_protection(); return 0; }
    if (!strcmp(mode, "un")) { notifications(argc > 2 ? strtoul(argv[2], NULL, 10) : 0); return 0; }
    if (!strcmp(mode, "facts")) { facts("facts"); return 0; }
    out = fopen([dir stringByAppendingFormat:@"/%s.txt", name].fileSystemRepresentation, "a");
    if (!out) return 9;
    if (!strcmp(mode, "daemon")) { daemon_mode(name); return 0; }
    if (!strcmp(mode, "agent")) { facts(name); list_documents(name); P("-- done\n"); sleep(20); return 0; }
    if (!strcmp(mode, "sm")) {
      SMAppService *a = [SMAppService agentServiceWithPlistName:@"dev.agentdeck-probe.agent.plist"];
      NSError *e = nil;
      P("  SMAppService status before=%ld\n", (long)a.status);
      BOOL ok = argc > 4 ? [a unregisterAndReturnError:&e] : [a registerAndReturnError:&e];
      P("  SMAppService %s=%d error=%s status=%ld\n", argc > 4 ? "unregister" : "register", ok, e.description.UTF8String ?: "none", (long)a.status);
      return 0;
    }
    if (!strcmp(mode, "gui-un")) {
      NSApplication *app = [NSApplication sharedApplication];
      dispatch_async(dispatch_get_global_queue(0, 0), ^{
        P("[%s] build=%d ppid=%d\n", name, BUILD, getppid());
        notifications(argc > 4 ? strtoul(argv[4], NULL, 10) : 0);
        P("-- done\n");
        exit(0);
      });
      [app run];
    }
    if (!strcmp(mode, "gui")) {
      facts(name);
      spawn_self(dir, [NSString stringWithFormat:@"%s-daemon", name].UTF8String, false);
      spawn_self(dir, [NSString stringWithFormat:@"%s-disclaimed", name].UTF8String, true);
      NSApplication *app = [NSApplication sharedApplication];
      dispatch_async(dispatch_get_global_queue(0, 0), ^{
        notifications(argc > 4 ? strtoul(argv[4], NULL, 10) : 0);
        for (int i = 0; i < 5; i++) { suppression(name); sleep(5); }
        P("-- gui exits\n");
        exit(0);
      });
      [app run];
    }
  }
  return 0;
}
