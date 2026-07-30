import { Alert, Button, Form, Input, InputNumber, Switch } from 'antd'
import { Save } from 'lucide-react'
import type { SystemConfig } from '../api'
import { ConfigError, ConfigLoading, PageHeader } from '../components'
import { useConfig, useSaveConfig } from '../config-hooks'

export default function SettingsPage() {
  const query = useConfig()
  const save = useSaveConfig()
  const [form] = Form.useForm<SystemConfig>()
  if (query.isLoading) return <ConfigLoading />
  if (query.isError || !query.data) return <ConfigError />
  const current = query.data

  return (
    <>
      <PageHeader title="系统设置" description="调度、空间回收和 Web 服务参数" />
      <Form className="settings-form" form={form} layout="vertical" requiredMark={false} initialValues={current.config.system} onFinish={(system) => save.mutate({ current, config: { ...current.config, system } })}>
        <section className="settings-section">
          <h3>任务调度</h3>
          <Form.Item name="auto_tasks_enabled" label="自动任务总开关" valuePropName="checked"><Switch /></Form.Item>
          <div className="form-grid-3"><Form.Item name="reconnect_interval_secs" label="离线重连间隔" rules={[{ required: true }]}><InputNumber min={1} precision={0} addonAfter="秒" className="full-input" /></Form.Item><Form.Item name="deletion_retry_interval_secs" label="删除检查间隔" rules={[{ required: true }]}><InputNumber min={1} precision={0} addonAfter="秒" className="full-input" /></Form.Item><Form.Item name="deletion_attempt_interval_secs" label="候选处理间隔" rules={[{ required: true }]}><InputNumber min={1} precision={0} addonAfter="秒" className="full-input" /></Form.Item></div>
        </section>
        <section className="settings-section">
          <h3>区域与服务</h3>
          <Alert className="form-alert" type="info" showIcon message="监听地址和 Web 端口将在重启 pt-flow 后生效" />
          <div className="form-grid"><Form.Item name="timezone" label="时区" rules={[{ required: true, pattern: /^[^/]+\/[^/]+$/ }]}><Input /></Form.Item><Form.Item name="web_port" label="Web 端口" rules={[{ required: true }]}><InputNumber min={1} max={65535} precision={0} className="full-input" /></Form.Item></div>
          <Form.Item name="web_bind" label="监听地址" rules={[{ required: true }]}><Input /></Form.Item>
        </section>
        <Button type="primary" htmlType="submit" icon={<Save size={16} />} loading={save.isPending}>保存系统设置</Button>
      </Form>
    </>
  )
}
