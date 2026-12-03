// The setup window's only bridge: it hands the typed server address to the app and gets back
// whether it worked. The server's own pages never get this preload.
import { contextBridge, ipcRenderer } from 'electron';

contextBridge.exposeInMainWorld('zmBaton', {
  suggested: (): Promise<{ server: string; problem: string | null } | null> => ipcRenderer.invoke('zm-baton:suggested-server'),
  connect: (address: string): Promise<{ ok: boolean; message?: string }> => ipcRenderer.invoke('zm-baton:connect', String(address)),
});
