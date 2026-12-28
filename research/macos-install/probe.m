// Throwaway: what a running program can still do after its bundle on disk was replaced. Never merged.
#import <Foundation/Foundation.h>
#import <Security/Security.h>
#include <libproc.h>
#include <mach-o/dyld.h>
#pragma clang diagnostic ignored "-Wdeprecated-declarations"
#ifndef BUILD
#define BUILD 1
#endif
__attribute__((used)) static const int build_number = BUILD;

static const char *msg(OSStatus s) {
  static char b[256];
  NSString *m = CFBridgingRelease(SecCopyErrorMessageString(s, NULL));
  snprintf(b, sizeof b, "%d (%s)", (int)s, m.UTF8String ?: "");
  return b;
}
static const char *svc = "agentdeck-probe", *account = "github.com/probe";
static void look(const char *when, const char *kcpath) {
  char p[PROC_PIDPATHINFO_MAXSIZE] = "(none)";
  if (proc_pidpath(getpid(), p, sizeof p) <= 0) snprintf(p, sizeof p, "(errno %d)", errno);
  char e[1024]; uint32_t n = sizeof e; _NSGetExecutablePath(e, &n);
  printf("[%s] build=%d\n  proc_pidpath %s\n  launched as  %s\n", when, build_number, p, e);
  SecCodeRef me = NULL; SecStaticCodeRef st = NULL;
  SecCodeCopySelf(kSecCSDefaultFlags, &me);
  printf("  SecCodeCheckValidity %s\n", msg(SecCodeCheckValidity(me, kSecCSDefaultFlags, NULL)));
  OSStatus s = SecCodeCopyStaticCode(me, kSecCSDefaultFlags, &st);
  printf("  SecCodeCopyStaticCode %s\n", msg(s));
  if (st) printf("  SecStaticCodeCheckValidity %s\n", msg(SecStaticCodeCheckValidity(st, kSecCSDefaultFlags, NULL)));
  SecKeychainSetUserInteractionAllowed(false);
  SecKeychainRef kc = NULL; SecKeychainOpen(kcpath, &kc);
  UInt32 len = 0; void *data = NULL;
  s = SecKeychainFindGenericPassword(kc, strlen(svc), svc, strlen(account), account, &len, &data, NULL);
  printf("  keychain read %s\n", msg(s));
  char a2[64]; snprintf(a2, sizeof a2, "github.com/%s", when);
  s = SecKeychainAddGenericPassword(kc, strlen(svc), svc, strlen(a2), a2, 5, "two-2", NULL);
  printf("  keychain add a new item %s\n", msg(s));
  if (!s) {
    s = SecKeychainFindGenericPassword(kc, strlen(svc), svc, strlen(a2), a2, &len, &data, NULL);
    printf("  keychain read it back %s\n", msg(s));
  }
  fflush(stdout);
}
int main(int argc, char **argv) {
  @autoreleasepool {
    if (argc < 3) return 2;
    if (!strcmp(argv[1], "add")) {
      SecKeychainSetUserInteractionAllowed(false);
      SecKeychainRef kc = NULL; SecKeychainOpen(argv[2], &kc);
      printf("  add %s\n", msg(SecKeychainAddGenericPassword(kc, strlen(svc), svc, strlen(account), account, 5, "one-1", NULL)));
      return 0;
    }
    if (!strcmp(argv[1], "once")) { look("once", argv[2]); return 0; }
    char line[256]; // daemon: one look per line on stdin
    while (fgets(line, sizeof line, stdin)) { line[strcspn(line, "\n")] = 0; look(line, argv[2]); }
  }
  return 0;
}
