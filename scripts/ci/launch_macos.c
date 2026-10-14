// A native bundle entry point keeps Finder launch and macOS permissions tied
// to the app. Do not replace this with a shell script in Contents/MacOS.
#include <mach-o/dyld.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <unistd.h>

static void fail(const char *operation) {
    perror(operation);
    exit(EXIT_FAILURE);
}

int main(int argc, char **argv) {
    (void)argc;
    uint32_t capacity = 0;
    (void)_NSGetExecutablePath(NULL, &capacity);
    char *executable = malloc(capacity);
    if (executable == NULL) {
        fail("Cannot allocate launcher path");
    }
    if (_NSGetExecutablePath(executable, &capacity) != 0) {
        fprintf(stderr, "Cannot locate the app launcher\n");
        return EXIT_FAILURE;
    }
    char *separator = strrchr(executable, '/');
    if (separator == NULL) {
        fprintf(stderr, "The app launcher path has no directory\n");
        return EXIT_FAILURE;
    }
    separator[1] = '\0';
    char *target = NULL;
    if (asprintf(&target, "%sfolder", executable) < 0) {
        fail("Cannot allocate app path");
    }
    const char *old_path = getenv("PATH");
    if (old_path == NULL) {
        old_path = "/usr/bin:/bin:/usr/sbin:/sbin";
    }
    char *search_path = NULL;
    if (asprintf(&search_path, "/opt/homebrew/bin:/usr/local/bin:%s", old_path) < 0) {
        fail("Cannot allocate media tool search path");
    }
    if (setenv("PATH", search_path, 1) != 0) {
        fail("Cannot set media tool search path");
    }
    free(executable);
    free(search_path);
    argv[0] = target;
    execv(target, argv);
    fail("Cannot launch Folder DIT");
}
