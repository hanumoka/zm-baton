// The server window's only bridge (zm-docs DEC-0281 5항): the development workspace screen asks the app
// for this PC's ADE, and the app starts it if need be. The app answers only the main frame of its own
// window on its own server (main.ts); nothing else crosses, and the page still gets no Node access.
import { contextBridge, ipcRenderer } from 'electron';

contextBridge.exposeInMainWorld('zmBatonDesktop', {
  ade: (): Promise<{ baseUrl: string; token: string } | { problem: string } | null> => ipcRenderer.invoke('zm-baton:ade'),
});
