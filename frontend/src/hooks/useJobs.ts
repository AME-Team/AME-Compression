import { useState, useEffect, useCallback, useRef } from 'react'
import { useTranslation } from 'react-i18next'
import { api, initializeApi } from '../services/api'
import { cancelJob as cancelNativeJob, isTauriRuntime, listJobs } from '../services/jobs'
import { sendNotification as sendDesktopNotification } from '../services/desktop'
import type { Job } from '../types'

export const useJobs = (): {
  jobs: Job[]
  cancelJob: (taskId: string) => Promise<void>
} => {
  const [jobs, setJobs] = useState<Job[]>([])
  const prevJobsRef = useRef<Map<string, string>>(new Map())
  const { t } = useTranslation()

  const sendNotification = useCallback((title: string, body: string) => {
    void sendDesktopNotification(title, body)
  }, [])

  const fetchJobs = useCallback(async () => {
    try {
      // The native queue is the source of truth inside the desktop shell; the
      // Flask list is only for the browser build.
      let newJobs: Job[]
      if (isTauriRuntime()) {
        // Audio jobs still run in Flask, so the window shows both queues: reads
        // only, and native ids are prefixed so cancellation reaches the right
        // one.
        const native = await listJobs()
        let remote: Job[] = []
        try {
          await initializeApi()
          remote = (await api.get<Job[]>('/jobs')).data
        } catch {
          remote = []
        }
        newJobs = [...remote, ...native]
      } else {
        await initializeApi()
        const response = await api.get<Job[]>('/jobs')
        newJobs = response.data
      }

      const prevMap = prevJobsRef.current
      const newMap = new Map<string, string>()

      let prevRunningCount = 0
      for (const [_, status] of prevMap.entries()) {
        if (status === 'running' || status === 'starting' || status === 'pending') {
          prevRunningCount++
        }
      }

      let currentRunningCount = 0
      const newlyFinished: Job[] = []

      for (const job of newJobs) {
        newMap.set(job.id, job.status)
        if (job.status === 'running' || job.status === 'starting' || job.status === 'pending') {
          currentRunningCount++
        }

        const prevStatus = prevMap.get(job.id)
        if (prevStatus) {
          const wasRunning =
            prevStatus === 'running' || prevStatus === 'starting' || prevStatus === 'pending'
          if (wasRunning && (job.status === 'success' || job.status === 'failed')) {
            newlyFinished.push(job)
          }
        }
      }

      if (prevRunningCount > 0 && currentRunningCount === 0 && newlyFinished.length > 0) {
        if (newlyFinished.length === 1 && newlyFinished[0]) {
          const job = newlyFinished[0]
          if (job.status === 'success') {
            sendNotification(
              t('compress.complete'),
              t('notification.success_body', { type: t('nav.' + job.type) }),
            )
          } else if (job.status === 'failed') {
            sendNotification(
              t('compress.failed'),
              t('notification.failed_body', { type: t('nav.' + job.type) }),
            )
          }
        } else {
          const successCount = newlyFinished.filter((j) => j.status === 'success').length
          const failedCount = newlyFinished.length - successCount
          if (failedCount === 0) {
            sendNotification(t('compress.complete'), t('notification.batch_complete_body'))
          } else {
            sendNotification(
              t('compress.partial_failure'),
              t('notification.batch_mixed_body', { success: successCount, failed: failedCount }),
            )
          }
        }
      }

      prevJobsRef.current = newMap
      setJobs(newJobs)
    } catch (error) {
      console.error('Failed to fetch jobs', error)
    }
  }, [t, sendNotification])

  useEffect(() => {
    void fetchJobs()
    const interval = setInterval(() => {
      void fetchJobs()
    }, 1000)
    return () => {
      clearInterval(interval)
    }
  }, [fetchJobs])

  const cancelJob = async (taskId: string): Promise<void> => {
    try {
      // Native ids carry the `n` prefix; anything else still belongs to Flask,
      // where audio jobs live until PR-B2 ports them.
      if (isTauriRuntime() && taskId.startsWith('n')) {
        await cancelNativeJob(taskId)
      } else {
        await initializeApi()
        await api.delete<unknown>(`/jobs/${taskId}`)
      }
      void fetchJobs()
    } catch (error) {
      console.error('Failed to cancel job', error)
    }
  }

  return { jobs, cancelJob }
}
