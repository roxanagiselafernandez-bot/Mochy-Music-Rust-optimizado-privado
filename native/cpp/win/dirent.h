// stands in for the posix header on windows: the only code that uses it lists
// folders for scripts, and MOCHY_EEL_SANDBOX leaves that builtin out
#pragma once
#include <stddef.h>
typedef struct DIR DIR;
struct dirent { char d_name[1]; };
static DIR* opendir(const char* path) { (void)path; return NULL; }
static struct dirent* readdir(DIR* dir) { (void)dir; return NULL; }
static int closedir(DIR* dir) { (void)dir; return 0; }
