import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { message } from 'antd'
import { ApiError, AppConfig, ConfigResponse, api } from './api'

export const configQueryKey = ['config'] as const

export function useConfig() {
  return useQuery({ queryKey: configQueryKey, queryFn: api.config })
}

export function useSaveConfig() {
  const queryClient = useQueryClient()
  return useMutation({
    mutationFn: ({ current, config }: { current: ConfigResponse; config: AppConfig }) =>
      api.saveConfig(current.revision, config),
    onSuccess: (saved) => {
      queryClient.setQueryData(configQueryKey, saved)
      queryClient.invalidateQueries({ queryKey: ['system-status'] })
      message.success('配置已保存')
    },
    onError: (error: ApiError) => {
      if (error.status === 409) queryClient.invalidateQueries({ queryKey: configQueryKey })
      message.error(error.message)
    },
  })
}

