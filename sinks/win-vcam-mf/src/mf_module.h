// Process-wide COM object/lock accounting for the media source DLL.
#pragma once

namespace vcam_mf {

void ModuleObjectCreated();
void ModuleObjectDestroyed();
void ModuleLockServer(bool lock);
bool ModuleCanUnload();

}  // namespace vcam_mf
