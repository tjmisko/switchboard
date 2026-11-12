// switchboard-launch PROGRAM [ARGS...]: run PROGRAM as a child and exit with its status.
//
// macOS privacy grants (Accessibility, Automation) belong to the responsible process,
// which for a LaunchAgent is the job's executable and is inherited by its children.
// tccd on macOS 27 does not accept a self-signed certificate requirement, and an
// ad-hoc signature changes with every build, so launchd runs this small program,
// which is built once and rarely changes: its grant survives every switchboard rebuild.
// It spawns instead of exec'ing, because exec would make switchboard the responsible binary.
#include <errno.h>
#include <limits.h>
#include <signal.h>
#include <spawn.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/wait.h>
#include <mach-o/dyld.h>

extern char **environ;
static volatile pid_t child = 0;

static void forward(int sig) {
  if (child > 0) kill(child, sig);
}

int main(int argc, char **argv) {
  if (argc < 2) {
    fprintf(stderr, "usage: switchboard-launch PROGRAM [ARGS...]\n");
    return 64;
  }
  // Tell switchboard which binary holds the grant, so it names the right one to grant.
  char self[PATH_MAX];
  uint32_t size = sizeof self;
  if (_NSGetExecutablePath(self, &size) == 0) setenv("SWITCHBOARD_LAUNCHER", self, 1);
  signal(SIGTERM, forward);
  signal(SIGINT, forward);
  signal(SIGHUP, forward);
  pid_t pid;
  int error = posix_spawn(&pid, argv[1], NULL, NULL, argv + 1, environ);
  if (error != 0) {
    fprintf(stderr, "switchboard-launch: %s: %s\n", argv[1], strerror(error));
    return 127;
  }
  child = pid;
  int status;
  while (waitpid(pid, &status, 0) < 0) {
    if (errno != EINTR) return 1;
  }
  if (WIFEXITED(status)) return WEXITSTATUS(status);
  return 128 + WTERMSIG(status);
}
