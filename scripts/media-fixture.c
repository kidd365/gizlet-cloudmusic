#define main gizlet_runtime_regression
#include "gizlet_app_test.c"
#undef main

bool __wrap_IsWindowHidden(void)
{
    static bool initialized = false;
    static float previous = -1.0f;
    if (!initialized) {
        GizletAppInit();
        initialized = true;
    }
    GizletAppPoll();
    if (previous != musicVolume) {
        fprintf(stderr, "media fixture music %.2f\n", musicVolume);
        previous = musicVolume;
    }
    return GizletAppHidden();
}

bool __wrap_IsWindowFocused(void)
{
    return !(CORE.Window.flags & FLAG_WINDOW_UNFOCUSED);
}
