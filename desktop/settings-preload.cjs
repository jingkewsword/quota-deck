'use strict'

const { contextBridge, ipcRenderer } = require('electron')

contextBridge.exposeInMainWorld('settings', {
  read: () => ipcRenderer.invoke('settings:read'),
  navigate: (page, chartPage) => ipcRenderer.send('settings:navigate', page, chartPage),
  select: key => ipcRenderer.send('settings:select', key),
  resetTuning: () => ipcRenderer.send('settings:reset-tuning'),
  adjust: (key, value) => ipcRenderer.send('settings:adjust', key, value),
  open: destination => ipcRenderer.send('settings:open', destination),
  close: () => ipcRenderer.send('settings:close'),
  subscribe: listener => {
    ipcRenderer.on('settings:update', (_event, model) => listener(model))
  }
})
