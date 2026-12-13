'use strict'

const { contextBridge, ipcRenderer } = require('electron')

contextBridge.exposeInMainWorld('weeklyReport', {
  onReport: callback => { ipcRenderer.on('weekly-report:data', (_event, data) => callback(data)) },
  savePng: bytes => ipcRenderer.invoke('weekly-report:save', bytes)
})
