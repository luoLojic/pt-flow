import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { Alert, Button, Result, Skeleton, Tag, Typography, message } from 'antd'
import type { AdminAccount } from '../api'
import { api } from '../api'
import { PageHeader } from '../components'

const { Text, Title } = Typography

export default function DashboardPage({ account }: { account: AdminAccount }) {
  const status = useQuery({ queryKey: ['system-status'], queryFn: api.systemStatus })
  const queryClient = useQueryClient()
  const resume = useMutation({
    mutationFn: api.resumeAutomaticTasks,
    onSuccess: () => {
      message.success('所有自动任务已恢复')
      queryClient.invalidateQueries({ queryKey: ['system-status'] })
    },
    onError: (error: Error) => message.error(error.message),
  })

  return (
    <>
      <PageHeader
        title="仪表盘"
        description="系统、站点和下载器运行概览"
        action={<div className="row-actions"><Tag color={status.data?.global_pause ? 'error' : 'success'}>{status.data?.global_pause ? '全局暂停' : '运行正常'}</Tag>{status.data?.global_pause && <Button danger loading={resume.isPending} onClick={() => resume.mutate()}>恢复所有任务</Button>}</div>}
      />
      {account.uses_default_password && <Alert className="security-alert" type="warning" showIcon message="当前正在使用默认管理员密码" />}
      {status.isLoading ? <Skeleton active /> : status.isError || !status.data ? (
        <Result status="warning" title="系统状态暂时不可用" />
      ) : (
        <section className="status-grid" aria-label="系统状态">
          <div className="metric"><Text type="secondary">自动任务</Text><strong>{status.data.auto_tasks_enabled ? '已启用' : '已停用'}</strong></div>
          <div className="metric"><Text type="secondary">站点账号</Text><strong>{status.data.site_count}</strong></div>
          <div className="metric"><Text type="secondary">下载器</Text><strong>{status.data.downloader_count}</strong></div>
          <div className="metric"><Text type="secondary">下载规则</Text><strong>{status.data.rule_count}</strong></div>
          <div className="metric"><Text type="secondary">24小时删除失败</Text><strong>{status.data.delete_failures_24h}</strong></div>
        </section>
      )}
      <section className="dashboard-section">
        <Title level={3}>运行状态</Title>
        <div className="status-line"><Text>时区</Text><Text strong>{status.data?.timezone ?? 'Asia/Shanghai'}</Text></div>
        <div className="status-line"><Text>全局任务</Text><Text strong>{status.data?.auto_tasks_enabled ? '运行中' : '已停用'}</Text></div>
      </section>
    </>
  )
}
