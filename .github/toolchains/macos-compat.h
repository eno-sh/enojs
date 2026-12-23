#ifndef ENO_MACOS_COMPAT_H
#define ENO_MACOS_COMPAT_H

#ifdef __APPLE__
#include <mach/vm_statistics.h>
#ifndef VM_MEMORY_APPLICATION_SPECIFIC_2
#define VM_MEMORY_APPLICATION_SPECIFIC_2 241
#endif
#endif

#endif
